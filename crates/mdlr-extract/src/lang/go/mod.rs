//! Go.
//!
//! Files: what `go build ./...` from the root would compile on this machine,
//! minus tests and generated files (see [`project`]).
//!
//! Ids are path based:
//! - `dir/file.go::Func` for functions; a file's second and later `init`
//!   functions are `init_1`, `init_2`, ...
//! - `dir/file.go::Type::Method` for methods, with the method's file and the
//!   receiver's type name (pointer or not); the parent is
//!   `dir/file.go::Type`, in the method's file, whether or not the type is
//!   declared there. Methods whose receiver has more than one type parameter
//!   are skipped.
//! - `dir/file.go::Type` (kind Struct) for top-level struct and interface
//!   types.

mod calls;
mod cognitive;
mod constraints;
mod project;

use super::{Language, SourceFile};
use crate::syntax::{new_unit, text};
use crate::tokens::TokenRules;
use mdlr_core::{Unit, UnitKind};
use project::Project;
use std::path::{Path, PathBuf};
use tree_sitter::Node;

pub(crate) struct Go {
    project: Project,
}

impl Go {
    pub(crate) fn new(root: &Path, files: &[PathBuf]) -> Self {
        Self { project: Project::new(root, files) }
    }
}

impl Language for Go {
    /// `nil`, `true`, `false` and `iota` are predeclared identifiers, not
    /// keywords.
    fn token_rules(&self) -> TokenRules {
        TokenRules { ids: &["nil", "true", "false", "iota"], skip: &[";"] }
    }

    fn grammar(&self, _ext: &str) -> tree_sitter::Language {
        tree_sitter_go::LANGUAGE.into()
    }

    fn includes(&self, rel: &Path) -> bool {
        self.project.includes(rel)
    }

    fn extract(
        &self,
        file: &SourceFile,
        tree: &tree_sitter::Tree,
    ) -> Vec<Unit> {
        let root = tree.root_node();
        let src = file.text;
        let dir = project::dir_of(file.rel);
        let imports = self.project.imports(&project::import_specs(root, src));
        let ctx = calls::FileContext {
            project: &self.project,
            dir: &dir,
            imports: &imports,
            src,
        };
        let path = file.rel.to_string_lossy();

        let mut units = Vec::new();
        let mut init_count = 0;
        let mut cursor = root.walk();
        let decls: Vec<Node> = root.named_children(&mut cursor).collect();
        for &decl in &decls {
            match decl.kind() {
                "type_declaration" => {
                    let mut cursor = decl.walk();
                    for spec in decl.named_children(&mut cursor) {
                        let (Some(name), Some(ty)) = (
                            spec.child_by_field_name("name"),
                            spec.child_by_field_name("type"),
                        ) else {
                            continue;
                        };
                        if matches!(
                            ty.kind(),
                            "struct_type" | "interface_type"
                        ) {
                            let id = format!("{path}::{}", text(name, src));
                            units.push(new_unit(
                                id,
                                UnitKind::Struct,
                                file.rel,
                                spec,
                                None,
                                Vec::new(),
                                0,
                            ));
                        }
                    }
                }
                "function_declaration" => {
                    let Some(name) = decl.child_by_field_name("name") else {
                        continue;
                    };
                    let mut name = text(name, src).to_string();
                    if name == "init" {
                        if init_count > 0 {
                            name = format!("init_{init_count}");
                        }
                        init_count += 1;
                    }
                    units.push(func_unit(
                        &ctx,
                        file,
                        decl,
                        format!("{path}::{name}"),
                        None,
                        UnitKind::Function,
                    ));
                }
                _ => {}
            }
        }
        for &decl in &decls {
            if decl.kind() != "method_declaration" {
                continue;
            }
            let receiver = decl.child_by_field_name("receiver");
            let Some(type_name) =
                receiver.and_then(|r| project::receiver_type_name(r, src))
            else {
                continue;
            };
            let Some(name) = decl.child_by_field_name("name") else {
                continue;
            };
            let parent = format!("{path}::{type_name}");
            let id = format!("{parent}::{}", text(name, src));
            units.push(func_unit(
                &ctx,
                file,
                decl,
                id,
                Some(parent),
                UnitKind::Method,
            ));
        }
        units
    }
}

fn func_unit(
    ctx: &calls::FileContext,
    file: &SourceFile,
    decl: Node,
    id: String,
    parent: Option<String>,
    kind: UnitKind,
) -> Unit {
    let (calls, cognitive) = match decl.child_by_field_name("body") {
        Some(body) => {
            (calls::calls(ctx, decl, body), cognitive::cognitive(body))
        }
        None => (Vec::new(), 0),
    };
    new_unit(id, kind, file.rel, decl, parent, calls, cognitive)
}
