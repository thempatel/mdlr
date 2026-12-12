//! The project being analyzed: its root, its `.mdlr` folder, and the units
//! parsed from its source files.

use crate::ignores_store::IgnoresStore;
use mdlr_extract::FileUnits;
use std::path::{Path, PathBuf};

pub struct Project {
    root: PathBuf,
}

impl Project {
    pub fn open(root: &Path) -> Self {
        let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn ignores(&self) -> IgnoresStore {
        IgnoresStore::new(self.root.join(".mdlr"))
    }

    /// Parse every source file git doesn't ignore. Paths in the result are
    /// relative to the root.
    #[tracing::instrument(name = "extract", skip_all)]
    pub fn extract(&self) -> Vec<FileUnits> {
        let files = mdlr_extract::project_files(&self.root);
        mdlr_extract::extract(&self.root, &files)
    }
}
