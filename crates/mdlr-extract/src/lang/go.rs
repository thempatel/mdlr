//! Go.

use super::{Language, SourceFile};
use mdlr_core::Unit;
use std::path::{Path, PathBuf};

pub(crate) struct Go {}

impl Go {
    pub(crate) fn new(_root: &Path, _files: &[PathBuf]) -> Self {
        Self {}
    }
}

impl Language for Go {
    fn grammar(&self, _ext: &str) -> tree_sitter::Language {
        tree_sitter_go::LANGUAGE.into()
    }

    fn extract(
        &self,
        _file: &SourceFile,
        _tree: &tree_sitter::Tree,
    ) -> Vec<Unit> {
        Vec::new()
    }
}
