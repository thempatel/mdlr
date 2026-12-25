//! One module per language. Each owns its file extensions, its tree-sitter
//! grammar, its unit id scheme, its call text and its cognitive complexity
//! rules.

mod go;
mod python;
mod rust;
mod swift;
mod typescript;

use crate::tokens::TokenRules;
use mdlr_core::{Token, Unit};
use std::path::{Path, PathBuf};

/// A source file handed to a language's extractor.
pub(crate) struct SourceFile<'a> {
    /// Path relative to the project root.
    pub rel: &'a Path,
    pub text: &'a str,
}

pub(crate) trait Language: Sync {
    /// The tree-sitter grammar for a file with extension `ext` (one of the
    /// extensions this language was registered with).
    fn grammar(&self, ext: &str) -> tree_sitter::Language;

    /// Whether to extract `rel` at all. Lets a language skip files outside
    /// its project structure (e.g. Rust files no crate's module tree reaches).
    fn includes(&self, _rel: &Path) -> bool {
        true
    }

    fn extract(
        &self,
        file: &SourceFile,
        tree: &tree_sitter::Tree,
    ) -> Vec<Unit>;

    /// This language's exceptions to the default copy-detection tokens.
    fn token_rules(&self) -> TokenRules {
        TokenRules::default()
    }
}

const RUST_EXTENSIONS: &[&str] = &["rs"];
const TYPESCRIPT_EXTENSIONS: &[&str] = &["ts", "tsx", "js", "jsx"];
const PYTHON_EXTENSIONS: &[&str] = &["py", "pyi"];
const GO_EXTENSIONS: &[&str] = &["go"];
const SWIFT_EXTENSIONS: &[&str] = &["swift"];

/// Whether `path` is a source file in a supported language, by extension.
pub fn is_source_path(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    [
        RUST_EXTENSIONS,
        TYPESCRIPT_EXTENSIONS,
        PYTHON_EXTENSIONS,
        GO_EXTENSIONS,
        SWIFT_EXTENSIONS,
    ]
    .iter()
    .any(|exts| exts.contains(&ext))
}

/// The languages, each prepared once per run with the project's file list.
pub(crate) struct Languages {
    by_extension: Vec<(&'static [&'static str], Box<dyn Language>)>,
}

impl Languages {
    pub(crate) fn new(root: &Path, files: &[PathBuf]) -> Self {
        Self {
            by_extension: vec![
                (RUST_EXTENSIONS, Box::new(rust::Rust::new(root, files))),
                (TYPESCRIPT_EXTENSIONS, Box::new(typescript::TypeScript)),
                (PYTHON_EXTENSIONS, Box::new(python::Python)),
                (GO_EXTENSIONS, Box::new(go::Go::new(root, files))),
                (SWIFT_EXTENSIONS, Box::new(swift::Swift::new(root, files))),
            ],
        }
    }

    /// Parse and extract one file. `None` when it is not a source file, its
    /// language skips it, or it cannot be read.
    pub(crate) fn extract_file(
        &self,
        root: &Path,
        rel: &Path,
    ) -> Option<(Vec<Unit>, Vec<Token>)> {
        let ext = rel.extension()?.to_str()?;
        let (_, language) =
            self.by_extension.iter().find(|(exts, _)| exts.contains(&ext))?;
        if !language.includes(rel) {
            return None;
        }
        let bytes = std::fs::read(root.join(rel)).ok()?;
        let text = String::from_utf8_lossy(&bytes);
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&language.grammar(ext)).ok()?;
        let tree = parser.parse(text.as_bytes(), None)?;
        let units = language.extract(&SourceFile { rel, text: &text }, &tree);
        let tokens =
            crate::tokens::tokens(&tree, &text, language.token_rules());
        Some((units, tokens))
    }
}
