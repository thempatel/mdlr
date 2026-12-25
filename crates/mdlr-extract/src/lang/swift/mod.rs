//! Swift.
//!
//! Units are functions, initializers, deinitializers, subscripts, properties
//! with code (computed, observed, or initialized with a closure) and the
//! types that hold them: classes, structs, enums, actors and protocols (all
//! kind Struct). See [`decls`] for what is left out.
//!
//! Ids are `path::Type::member`. Functions use Swift's full name, argument
//! labels included, because overloading by label is the norm: a table view
//! delegate has several methods called `tableView`, told apart as
//! `tableView(_:cellForRowAt:)` and `tableView(_:didSelectRowAt:)`. Members of
//! an extension take the extension's file and the extended type's name. When
//! an id repeats in a file (overloads by type, `#if` branches), the second is
//! suffixed `_1`, the third `_2`.
//!
//! Swift files name each other's declarations without importing them, so
//! calls are resolved against an index of the whole project (see [`project`]
//! and [`calls`]).

mod calls;
mod cognitive;
mod decls;
mod project;

use super::{Language, SourceFile};
use crate::syntax::new_unit;
use mdlr_core::Unit;
use project::Project;
use std::path::{Path, PathBuf};
use tree_sitter::Node;

/// Directories holding dependencies or build output, not project source.
const SKIPPED_DIRS: &[&str] =
    &["Pods", "Carthage", "DerivedData", "SourcePackages"];

/// Names given to generated files by SwiftGen and Sourcery, SwiftProtobuf,
/// and Apollo.
const GENERATED_SUFFIXES: &[&str] =
    &[".generated.swift", ".pb.swift", ".graphql.swift"];

pub(crate) struct Swift {
    project: Project,
}

impl Swift {
    pub(crate) fn new(root: &Path, files: &[PathBuf]) -> Self {
        Self { project: Project::new(root, files) }
    }
}

/// Whether `rel` is Swift source written for this project.
fn is_project_source(rel: &Path) -> bool {
    let name = rel.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.ends_with(".swift")
        && !GENERATED_SUFFIXES.iter().any(|s| name.ends_with(s))
        && !rel.components().any(|c| {
            c.as_os_str().to_str().is_some_and(|c| SKIPPED_DIRS.contains(&c))
        })
}

fn unit_path(rel: &Path) -> String {
    rel.to_string_lossy().replace('\\', "/")
}

impl Language for Swift {
    fn grammar(&self, _ext: &str) -> tree_sitter::Language {
        tree_sitter_swift::LANGUAGE.into()
    }

    fn includes(&self, rel: &Path) -> bool {
        is_project_source(rel)
    }

    fn extract(
        &self,
        file: &SourceFile,
        tree: &tree_sitter::Tree,
    ) -> Vec<Unit> {
        let path = unit_path(file.rel);
        let decls = decls::file_decls(tree.root_node(), &path, file.text);
        decls
            .iter()
            .filter_map(|decl| {
                let kind = decl.unit.clone()?;
                let mut unit = new_unit(
                    decl.id.clone(),
                    kind,
                    file.rel,
                    decl.node,
                    decl.parent.clone(),
                    calls::calls(&self.project, &path, decl, file.text),
                    decl.bodies
                        .iter()
                        .map(|&b| cognitive::cognitive(b, file.text))
                        .sum(),
                );
                unit.partial = has_syntax_error(decl.node);
                unit.forwards_to_super = decl.forwards_to_super;
                Some(unit)
            })
            .collect()
    }
}

/// Whether `node` holds a syntax error that can affect its metrics. Two kinds
/// can't: a zero-width error skips no source, and the empty tuple of
/// `send(())`, which the grammar has no rule for, parses as a
/// `tuple_expression` around a missing `!`.
fn has_syntax_error(node: Node) -> bool {
    if !node.has_error() {
        return false;
    }
    let is_empty = node.start_byte() == node.end_byte();
    if node.is_error() {
        return !is_empty;
    }
    if node.kind() == "bang" && is_empty {
        return node.parent().is_none_or(|p| p.kind() != "tuple_expression");
    }
    let mut cursor = node.walk();
    let mut inner =
        node.children(&mut cursor).filter(|c| c.has_error()).peekable();
    // With no child to blame, the node itself is or hides a missing token.
    inner.peek().is_none() || inner.any(has_syntax_error)
}

/// The named children of `node` that are not comments.
fn named_children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|c| !c.kind().contains("comment"))
        .collect()
}

fn child_of_kind<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).find(|c| c.kind() == kind)
}

/// Declarations that are units of their own wherever they appear, so their
/// code does not count toward the unit around them.
fn is_nested_unit(kind: &str) -> bool {
    matches!(
        kind,
        "function_declaration" | "class_declaration" | "protocol_declaration"
    )
}
