//! Rust.
//!
//! Units are the functions and structs of every crate in the workspace,
//! named by their module path (`crate::module::f`), and the functions of
//! impl blocks. A method of an impl on a struct, enum or union is a Method
//! with that type as parent (`crate::module::Type::f`); a function of an impl
//! on any other type (a reference, a primitive, a type parameter, a type from
//! outside the workspace) is a Function named like a free function. Items
//! inside function bodies, trait default methods and items produced by
//! macros are not units. Items disabled by `#[cfg]` are left out, `test`
//! included (see [`cfg`]).
//!
//! Integration tests, examples and benches are named after their file, so
//! their ids are qualified by package: `<package>::tests::<file>::f`.

mod calls;
mod cargo;
mod cfg;
mod cognitive;
mod macros;
mod project;
mod syntax_util;

use super::{Language, SourceFile};
use crate::syntax::{new_unit, text};
use crate::tokens::TokenRules;
use mdlr_core::{Unit, UnitKind};
use project::{Ns, Project, Res, active_items, impl_fns, impl_self_path};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use tree_sitter::{Node, Parser, Tree};

pub(crate) struct Rust {
    project: Project,
}

impl Rust {
    pub(crate) fn new(root: &Path, files: &[PathBuf]) -> Self {
        Self { project: Project::new(root, files) }
    }
}

impl Language for Rust {
    /// `self`, `super` and `crate` start paths like any other name, and
    /// primitive types are type names.
    fn token_rules(&self) -> TokenRules {
        TokenRules {
            ids: &["self", "super", "crate", "primitive_type"],
            skip: &[],
        }
    }

    fn grammar(&self, _ext: &str) -> tree_sitter::Language {
        tree_sitter_rust::LANGUAGE.into()
    }

    /// Only files some crate's module tree reaches.
    fn includes(&self, rel: &Path) -> bool {
        self.project.file_modules.contains_key(rel)
    }

    /// A file reached from several crates yields units in each. Their calls
    /// are all resolved in the first crate's copy of the file, so a call in
    /// shared code has one target whichever crate's unit makes it.
    fn extract(
        &self,
        file: &SourceFile,
        tree: &tree_sitter::Tree,
    ) -> Vec<Unit> {
        let mut units = Vec::new();
        let Some(modules) = self.project.file_modules.get(file.rel) else {
            return units;
        };
        let Some(&context) =
            modules.iter().min_by_key(|&&m| self.project.modules[m].krate)
        else {
            return units;
        };
        for &m in modules {
            self.items(tree.root_node(), m, context, file, &mut units);
        }
        units
    }
}

impl Rust {
    /// The units among the items of a file or inline module body, the items
    /// of module `m`. Calls are resolved in module `context`, the same code
    /// in another crate.
    fn items(
        &self,
        container: Node,
        m: usize,
        context: usize,
        file: &SourceFile,
        units: &mut Vec<Unit>,
    ) {
        let src = file.text;
        let module = &self.project.modules[m];
        for item in active_items(container, src) {
            match item.kind() {
                "function_item" => {
                    if let Some(unit) =
                        self.function(item, m, context, None, file)
                    {
                        units.push(unit);
                    }
                }
                "struct_item" => {
                    let Some(name) = item.child_by_field_name("name") else {
                        continue;
                    };
                    let id =
                        format!("{}::{}", module.id_prefix, text(name, src));
                    let mut unit = new_unit(
                        id,
                        UnitKind::Struct,
                        file.rel,
                        item,
                        None,
                        Vec::new(),
                        0,
                    );
                    set_start(&mut unit, item, src);
                    units.push(unit);
                }
                "impl_item" => {
                    for func in impl_fns(item, src) {
                        if let Some(unit) =
                            self.function(func, m, context, Some(item), file)
                        {
                            units.push(unit);
                        }
                    }
                }
                "mod_item" => {
                    let (Some(name), Some(body)) = (
                        item.child_by_field_name("name"),
                        item.child_by_field_name("body"),
                    ) else {
                        continue;
                    };
                    let name = text(name, src);
                    if let Some(&child) = module.children.get(name) {
                        let context_child = self.project.modules[context]
                            .children
                            .get(name)
                            .copied();
                        self.items(
                            body,
                            child,
                            context_child.unwrap_or(child),
                            file,
                            units,
                        );
                    }
                }
                _ => {}
            }
        }
    }

    /// A function unit of module `m`, inside `impl_item` if it has one.
    fn function(
        &self,
        func: Node,
        m: usize,
        context: usize,
        impl_item: Option<Node>,
        file: &SourceFile,
    ) -> Option<Unit> {
        let src = file.text;
        let body = func.child_by_field_name("body")?;
        let name = text(func.child_by_field_name("name")?, src);
        let parent = impl_item.and_then(|item| self.impl_parent(item, m, src));
        let (id, kind) = match &parent {
            Some(p) => (format!("{p}::{name}"), UnitKind::Method),
            None => (
                format!("{}::{name}", self.project.modules[m].id_prefix),
                UnitKind::Function,
            ),
        };
        let context_parent = match context == m {
            true => parent.clone(),
            false => {
                impl_item.and_then(|item| self.impl_parent(item, context, src))
            }
        };
        let context_prefix = &self.project.modules[context].id_prefix;
        let generic_items: Vec<Node> =
            impl_item.into_iter().chain([func]).collect();
        let scope = calls::Scope {
            project: &self.project,
            module: context,
            self_prefix: impl_item.map(|_| {
                context_parent
                    .clone()
                    .unwrap_or_else(|| context_prefix.clone())
            }),
            self_adt: context_parent,
            generics: calls::generics(
                &self.project,
                context,
                &generic_items,
                src,
            ),
        };
        let calls = calls::calls(func, body, src, &scope);
        let cognitive = cognitive::cognitive_complexity(body);
        let mut unit =
            new_unit(id, kind, file.rel, func, parent, calls, cognitive);
        set_start(&mut unit, func, src);
        Some(unit)
    }

    /// The struct/enum/union an impl block in module `m` is for, by id.
    fn impl_parent(
        &self,
        impl_item: Node,
        m: usize,
        src: &str,
    ) -> Option<String> {
        let path = impl_self_path(impl_item, src)?;
        match self.project.resolve(m, &path, Ns::Type) {
            Some(Res::Adt(id)) => Some(id),
            _ => None,
        }
    }
}

/// Move a unit's start to include its attributes and the comments attached
/// before it: comments directly above, up to a blank line, except that a
/// blank line followed by more `///` doc comments does not stop the
/// attachment. Inner (`//!`) comments never attach.
fn set_start(unit: &mut Unit, item: Node, src: &str) {
    let mut first = item;
    let mut prev = item.prev_sibling();
    while let Some(node) = prev {
        match node.kind() {
            "attribute_item" => first = node,
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        prev = node.prev_sibling();
    }
    let mut prev = first.prev_sibling();
    while let Some(node) = prev {
        if !matches!(node.kind(), "line_comment" | "block_comment") {
            break;
        }
        let comment = text(node, src);
        if comment.starts_with("//!") || comment.starts_with("/*!") {
            break;
        }
        let mut gap = src[node.end_byte()..first.start_byte()].to_string();
        if comment.ends_with('\n') {
            gap.insert(0, '\n');
        }
        if gap.contains("\n\n") && !is_outer_doc(comment) {
            break;
        }
        first = node;
        prev = node.prev_sibling();
    }
    let start = first.start_position();
    unit.span.start_line = start.row + 1;
    unit.span.start_col = start.column;
}

fn is_outer_doc(comment: &str) -> bool {
    if comment.starts_with("////") || comment.starts_with("/***") {
        return false;
    }
    comment.starts_with("///") || comment.starts_with("/**")
}

thread_local! {
    static PARSER: RefCell<Parser> = RefCell::new({
        let mut parser = Parser::new();
        parser.set_language(&tree_sitter_rust::LANGUAGE.into()).expect("tree-sitter-rust grammar loads");
        parser
    });
}

/// Parse Rust source that is not a file of the project: a file read while
/// building the module tree, a macro expansion, macro arguments.
fn parse(src: &str) -> Option<Tree> {
    PARSER.with(|p| p.borrow_mut().parse(src, None))
}
