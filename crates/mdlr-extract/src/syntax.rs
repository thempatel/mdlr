//! Helpers shared by the language extractors.

use mdlr_core::{Span, Unit, UnitKind};
use std::path::Path;
use tree_sitter::Node;

/// A node's span: 1-based lines, 0-based columns.
pub(crate) fn span(node: Node) -> Span {
    let (start, end) = (node.start_position(), node.end_position());
    Span {
        start_line: start.row + 1,
        start_col: start.column,
        end_line: end.row + 1,
        end_col: end.column,
    }
}

/// The source text a node covers.
pub(crate) fn text<'a>(node: Node, source: &'a str) -> &'a str {
    &source[node.byte_range()]
}

/// A unit for `node`. `partial` is set when the node holds a syntax error,
/// since its metrics then come from a partly recovered tree.
pub(crate) fn new_unit(
    id: String,
    kind: UnitKind,
    file: &Path,
    node: Node,
    parent: Option<String>,
    calls: Vec<String>,
    cognitive_complexity: usize,
) -> Unit {
    Unit {
        id,
        kind,
        file: file.to_path_buf(),
        span: span(node),
        reads: Vec::new(),
        writes: Vec::new(),
        calls,
        tags: Vec::new(),
        parent,
        cognitive_complexity,
        partial: node.has_error(),
    }
}
