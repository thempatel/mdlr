//! Python.

use super::{Language, SourceFile};
use mdlr_core::Unit;

pub(crate) struct Python;

impl Language for Python {
    fn grammar(&self, _ext: &str) -> tree_sitter::Language {
        tree_sitter_python::LANGUAGE.into()
    }

    fn extract(
        &self,
        _file: &SourceFile,
        _tree: &tree_sitter::Tree,
    ) -> Vec<Unit> {
        Vec::new()
    }
}
