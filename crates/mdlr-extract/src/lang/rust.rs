//! Rust.

use super::{Language, SourceFile};
use mdlr_core::Unit;
use std::path::{Path, PathBuf};

pub(crate) struct Rust {}

impl Rust {
    pub(crate) fn new(_root: &Path, _files: &[PathBuf]) -> Self {
        Self {}
    }
}

impl Language for Rust {
    fn grammar(&self, _ext: &str) -> tree_sitter::Language {
        tree_sitter_rust::LANGUAGE.into()
    }

    fn extract(
        &self,
        _file: &SourceFile,
        _tree: &tree_sitter::Tree,
    ) -> Vec<Unit> {
        Vec::new()
    }
}
