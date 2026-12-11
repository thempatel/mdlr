//! Paths and `use` trees as segment lists.

use crate::syntax::text;
use tree_sitter::Node;

/// One name brought into scope by a `use` (or `extern crate`).
#[derive(Debug, Clone)]
pub(super) struct Import {
    /// The name in scope; `None` for a glob import.
    pub name: Option<String>,
    /// The imported path. A leading `::` segment marks an external crate.
    pub path: Vec<String>,
}

/// The segments of a path in expression or `use` position: `a::b::c`,
/// `Self::f`, `crate::m::f`, `Vec::<u8>::new` (generic arguments dropped),
/// `<Foo>::f`. A leading `::` becomes a `::` segment. `None` for qualified
/// paths like `<T as Trait>::f`.
pub(super) fn path_segments(node: Node, src: &str) -> Option<Vec<String>> {
    match node.kind() {
        "identifier" | "type_identifier" | "self" | "super" | "crate" => {
            Some(vec![text(node, src).to_string()])
        }
        "metavariable" => {
            let t = text(node, src);
            (t == "$crate").then(|| vec![t.to_string()])
        }
        "scoped_identifier" | "scoped_type_identifier" => {
            let name = node.child_by_field_name("name")?;
            let mut segs = match node.child_by_field_name("path") {
                Some(path) => path_segments(path, src)?,
                None => vec!["::".to_string()],
            };
            segs.push(text(name, src).to_string());
            Some(segs)
        }
        "generic_type" | "generic_type_with_turbofish" => {
            path_segments(node.child_by_field_name("type")?, src)
        }
        "generic_function" => {
            path_segments(node.child_by_field_name("function")?, src)
        }
        "bracketed_type" => {
            let inner = node.named_child(0)?;
            if inner.kind() == "qualified_type" {
                return None;
            }
            type_path(inner, src)
        }
        _ => None,
    }
}

/// The path of a path type (`Foo`, `a::Foo`, `Foo<T>`), else `None`.
pub(super) fn type_path(node: Node, src: &str) -> Option<Vec<String>> {
    match node.kind() {
        "type_identifier"
        | "scoped_type_identifier"
        | "generic_type"
        | "scoped_identifier"
        | "identifier" => path_segments(node, src),
        _ => None,
    }
}

/// The names a `use` declaration brings into scope.
pub(super) fn use_imports(use_decl: Node, src: &str) -> Vec<Import> {
    let mut out = Vec::new();
    if let Some(arg) = use_decl.child_by_field_name("argument") {
        use_tree(arg, &[], src, &mut out);
    }
    out
}

fn use_tree(node: Node, prefix: &[String], src: &str, out: &mut Vec<Import>) {
    let joined = |segs: Vec<String>| -> Vec<String> {
        let mut path = prefix.to_vec();
        path.extend(segs);
        path
    };
    match node.kind() {
        "use_as_clause" => {
            let (Some(path), Some(alias)) = (
                node.child_by_field_name("path"),
                node.child_by_field_name("alias"),
            ) else {
                return;
            };
            let alias = text(alias, src);
            if alias == "_" {
                return;
            }
            if let Some(segs) = path_segments(path, src) {
                push_named(joined(segs), Some(alias.to_string()), out);
            }
        }
        "use_list" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                use_tree(child, prefix, src, out);
            }
        }
        "scoped_use_list" => {
            let path = match node.child_by_field_name("path") {
                Some(path) => path_segments(path, src),
                None => Some(vec!["::".to_string()]),
            };
            let (Some(segs), Some(list)) =
                (path, node.child_by_field_name("list"))
            else {
                return;
            };
            use_tree(list, &joined(segs), src, out);
        }
        "use_wildcard" => {
            let path = match node.named_child(0) {
                Some(path) => path_segments(path, src),
                None => Some(Vec::new()),
            };
            if let Some(segs) = path {
                out.push(Import { name: None, path: joined(segs) });
            }
        }
        _ => {
            if let Some(segs) = path_segments(node, src) {
                push_named(joined(segs), None, out);
            }
        }
    }
}

/// An import of `path`, named `alias` or after its last segment. `a::b::self`
/// imports `a::b` as `b`.
fn push_named(
    mut path: Vec<String>,
    alias: Option<String>,
    out: &mut Vec<Import>,
) {
    if path.last().is_some_and(|s| s == "self") && path.len() > 1 {
        path.pop();
    }
    let Some(last) = path.last() else { return };
    if matches!(last.as_str(), "self" | "super" | "crate" | "::")
        && alias.is_none()
    {
        return;
    }
    let name = alias.unwrap_or_else(|| last.clone());
    out.push(Import { name: Some(name), path });
}
