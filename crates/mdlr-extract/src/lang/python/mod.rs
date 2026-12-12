//! Python.
//!
//! Units are the functions and classes defined directly in a module, class
//! or function body; definitions under `if`, `try` and other compound
//! statements are not units. Ids are `<module path>::<scopes>.<name>`, where
//! the module path is the file path with `/` as `.` and `__init__` dropped:
//! `pkg/core.py` gives `pkg.core::Foo.bar`. Any function inside a class, at
//! any depth, is a method.

mod calls;
mod cognitive;

use super::{Language, SourceFile};
use crate::syntax::{new_unit, text};
use mdlr_core::{Unit, UnitKind};
use std::path::Path;
use tree_sitter::Node;

pub(crate) struct Python;

/// Directories holding environments, build output or caches, not project
/// source.
const SKIPPED_DIRS: &[&str] = &[
    "__pycache__",
    ".venv",
    "venv",
    ".tox",
    "build",
    "dist",
    ".eggs",
    "node_modules",
];

impl Language for Python {
    fn grammar(&self, _ext: &str) -> tree_sitter::Language {
        tree_sitter_python::LANGUAGE.into()
    }

    fn includes(&self, rel: &Path) -> bool {
        !rel.components().any(|c| {
            c.as_os_str().to_str().is_some_and(|c| SKIPPED_DIRS.contains(&c))
        })
    }

    fn extract(
        &self,
        file: &SourceFile,
        tree: &tree_sitter::Tree,
    ) -> Vec<Unit> {
        let mut extractor = Extractor {
            module: module_path(file.rel),
            file: file.rel,
            src: file.text,
            units: Vec::new(),
            scopes: Vec::new(),
            class_depth: 0,
        };
        extractor.visit_body(tree.root_node());
        extractor.units
    }
}

/// `src/pkg/core.py` → `src.pkg.core`, `src/pkg/__init__.py` → `src.pkg`.
fn module_path(rel: &Path) -> String {
    let rel = rel.to_string_lossy().replace('\\', "/");
    let stem = rel
        .strip_suffix(".pyi")
        .or_else(|| rel.strip_suffix(".py"))
        .unwrap_or(&rel);
    let module = stem.replace('/', ".");
    module.strip_suffix(".__init__").unwrap_or(&module).to_string()
}

struct Extractor<'a> {
    module: String,
    file: &'a Path,
    src: &'a str,
    units: Vec<Unit>,
    /// Names of the enclosing classes and functions, outermost first.
    scopes: Vec<String>,
    /// How many enclosing scopes are classes.
    class_depth: usize,
}

impl Extractor<'_> {
    fn id(&self, name: &str) -> String {
        match self.parent() {
            Some(parent) => format!("{parent}.{name}"),
            None => format!("{}::{name}", self.module),
        }
    }

    fn parent(&self) -> Option<String> {
        if self.scopes.is_empty() {
            return None;
        }
        Some(format!("{}::{}", self.module, self.scopes.join(".")))
    }

    /// Add a unit spanning `node` up to its last token: tree-sitter extends a
    /// block over comments that follow it, which are not part of the
    /// definition.
    fn push(
        &mut self,
        name: &str,
        kind: UnitKind,
        node: Node,
        calls: Vec<String>,
        cognitive: usize,
    ) {
        let mut unit = new_unit(
            self.id(name),
            kind,
            self.file,
            node,
            self.parent(),
            calls,
            cognitive,
        );
        let end = last_token(node).end_position();
        unit.span.end_line = end.row + 1;
        unit.span.end_col = end.column;
        self.units.push(unit);
    }

    /// Visit the definitions directly in a module or block.
    fn visit_body(&mut self, body: Node) {
        for stmt in children(body) {
            match stmt.kind() {
                "function_definition" => self.visit_function(stmt, stmt),
                "class_definition" => self.visit_class(stmt, stmt),
                "decorated_definition" => {
                    let Some(def) = stmt.child_by_field_name("definition")
                    else {
                        continue;
                    };
                    match def.kind() {
                        "function_definition" => {
                            self.visit_function(def, stmt)
                        }
                        "class_definition" => self.visit_class(def, stmt),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    /// `outer` is the node the unit spans: the definition, or its
    /// `decorated_definition` when it has decorators.
    fn visit_function(&mut self, def: Node, outer: Node) {
        let (Some(name), Some(body)) =
            (def.child_by_field_name("name"), def.child_by_field_name("body"))
        else {
            return;
        };
        let name = text(name, self.src);
        let kind = if self.class_depth > 0 {
            UnitKind::Method
        } else {
            UnitKind::Function
        };
        self.push(
            name,
            kind,
            outer,
            calls::block(body, self.src),
            cognitive::block(body, 0),
        );
        if self.class_depth > 0 && name == "__init__" {
            let unit = self.units.last_mut().expect("just pushed");
            unit.forwards_to_super = only_calls_super(body, self.src);
        }
        self.scopes.push(name.to_string());
        self.visit_body(body);
        self.scopes.pop();
    }

    fn visit_class(&mut self, def: Node, outer: Node) {
        let (Some(name), Some(body)) =
            (def.child_by_field_name("name"), def.child_by_field_name("body"))
        else {
            return;
        };
        let name = text(name, self.src);
        self.push(name, UnitKind::Struct, outer, Vec::new(), 0);
        self.scopes.push(name.to_string());
        self.class_depth += 1;
        self.visit_body(body);
        self.class_depth -= 1;
        self.scopes.pop();
    }
}

/// Named children, without comments and line continuations.
fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).filter(|c| !c.is_extra()).collect()
}

/// The last token in `node` that is not a comment.
fn last_token(mut node: Node) -> Node {
    loop {
        let mut cursor = node.walk();
        let last = node
            .children(&mut cursor)
            .filter(|c| !c.is_extra() && c.start_byte() < c.end_byte())
            .last();
        match last {
            Some(child) => node = child,
            None => return node,
        }
    }
}

/// The expression inside any number of parentheses.
fn unparen(mut node: Node) -> Node {
    while node.kind() == "parenthesized_expression" {
        match children(node).first() {
            Some(&inner) => node = inner,
            None => break,
        }
    }
    node
}

/// The positional arguments of a call, `*args` included; keyword arguments
/// and `**kwargs` are left out. A lone generator argument is returned as is.
fn positional_args(call: Node) -> Vec<Node> {
    let Some(args) = call.child_by_field_name("arguments") else {
        return Vec::new();
    };
    if args.kind() != "argument_list" {
        return vec![args];
    }
    children(args)
        .into_iter()
        .filter(|a| {
            !matches!(a.kind(), "keyword_argument" | "dictionary_splat")
        })
        .collect()
}

/// The value assigned by an assignment statement: the right-hand side of the
/// last target in `a = b = value`. `None` for a bare annotation `x: int`.
fn assigned_value(assignment: Node) -> Option<Node> {
    let mut right = assignment.child_by_field_name("right")?;
    while right.kind() == "assignment" {
        right = right.child_by_field_name("right")?;
    }
    Some(right)
}

/// Whether a function body, after any docstring, is only a
/// `super().__init__(...)` call.
fn only_calls_super(body: Node, src: &str) -> bool {
    let mut statements = children(body).into_iter().skip_while(|s| {
        s.kind() == "expression_statement"
            && s.named_child(0).is_some_and(|e| e.kind() == "string")
    });
    let (Some(statement), None) = (statements.next(), statements.next())
    else {
        return false;
    };
    let call = statement.named_child(0).filter(|c| c.kind() == "call");
    let method = call
        .and_then(|c| c.child_by_field_name("function"))
        .filter(|f| f.kind() == "attribute");
    method.is_some_and(|m| {
        let object = m.child_by_field_name("object");
        let attribute = m.child_by_field_name("attribute");
        attribute.is_some_and(|a| text(a, src) == "__init__")
            && object.is_some_and(|o| {
                o.kind() == "call"
                    && o.child_by_field_name("function")
                        .is_some_and(|f| text(f, src) == "super")
            })
    })
}
