//! Units (functions, methods, types) from source files, parsed with
//! tree-sitter.
//!
//! Extraction is syntactic only: no compiler, no type information, no cache.
//! Each run parses every source file, in parallel. Calls are recorded as the
//! text the source names them by, resolved to the language's unit ids where
//! the syntax alone allows it (imports, `self`, module paths); the graph
//! builder in `mdlr-core` matches the rest by name.

mod lang;
mod syntax;
mod tokens;

use mdlr_core::{Token, Unit};
use rayon::prelude::*;
use std::path::{Path, PathBuf};

pub use lang::is_source_path;

/// The units extracted from one source file.
#[derive(Debug, Clone)]
pub struct FileUnits {
    /// Path relative to the project root.
    pub path: PathBuf,
    pub units: Vec<Unit>,
    /// The file's normalized tokens, for copy-paste detection.
    pub tokens: Vec<Token>,
}

/// Every file under `root` that git would not ignore, relative to `root`.
/// Hidden files and directories are skipped.
pub fn project_files(root: &Path) -> Vec<PathBuf> {
    ignore::WalkBuilder::new(root)
        .hidden(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .require_git(false)
        .build()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .filter_map(|e| {
            e.path().strip_prefix(root).ok().map(Path::to_path_buf)
        })
        .collect()
}

/// Extract units from the source files among `files` (paths relative to
/// `root`, as [`project_files`] returns them). Non-source files are used only
/// as project context, e.g. `Cargo.toml` for Rust crate names.
pub fn extract(root: &Path, files: &[PathBuf]) -> Vec<FileUnits> {
    let languages = lang::Languages::new(root, files);
    let mut out: Vec<FileUnits> = files
        .par_iter()
        .filter_map(|rel| {
            let (units, tokens) = languages.extract_file(root, rel)?;
            Some(FileUnits { path: rel.clone(), units, tokens })
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}
