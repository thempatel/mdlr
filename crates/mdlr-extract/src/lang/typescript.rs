//! TypeScript and JavaScript.

use super::{Language, SourceFile};
use mdlr_core::Unit;

pub(crate) struct TypeScript;

impl Language for TypeScript {
    fn grammar(&self, ext: &str) -> tree_sitter::Language {
        match ext {
            "ts" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            _ => tree_sitter_typescript::LANGUAGE_TSX.into(),
        }
    }

    fn extract(
        &self,
        _file: &SourceFile,
        _tree: &tree_sitter::Tree,
    ) -> Vec<Unit> {
        Vec::new()
    }
}
