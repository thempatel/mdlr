//! A file's normalized token stream, from the leaves of its syntax tree.

use mdlr_core::Token;
use mdlr_core::tokens::{NORMALIZED_ID, NORMALIZED_LIT};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use tree_sitter::{Node, Tree, TreeCursor};

/// A language's exceptions to the default token rules.
#[derive(Default, Clone, Copy)]
pub(crate) struct TokenRules {
    /// Leaf kinds that are identifiers, besides kinds named `*identifier`
    /// (Rust `self`, Go `nil`).
    pub ids: &'static [&'static str],
    /// Leaf kinds that are not tokens (Go `;`).
    pub skip: &'static [&'static str],
}

/// The tokens of the tree parsed from `source`, in source order. A keyword
/// or punctuation leaf's kind is its text (`fn`, `{`), so it is used as is.
/// Tokens between `mdlr:ignore-start` and `mdlr:ignore-end` comments are
/// left out.
pub(crate) fn tokens(
    tree: &Tree,
    source: &str,
    rules: TokenRules,
) -> Vec<Token> {
    let mut out = Vec::new();
    let mut kinds = HashMap::new();
    let mut ignoring = false;
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        if is_comment(node) {
            let text = &source[node.byte_range()];
            if text.contains("mdlr:ignore-start") {
                ignoring = true;
            } else if text.contains("mdlr:ignore-end") {
                ignoring = false;
            }
        }
        match visit(node, rules, &mut kinds) {
            Visit::Descend if cursor.goto_first_child() => continue,
            Visit::Emit(value) if !ignoring => {
                let line = node.start_position().row as u32 + 1;
                out.push(Token { value, line });
            }
            _ => {}
        }
        if !next_node(&mut cursor) {
            return out;
        }
    }
}

enum Visit {
    /// The node is one token.
    Emit(&'static str),
    /// The node's tokens are its children's.
    Descend,
    /// The node has no tokens.
    Skip,
}

fn visit(
    node: Node,
    rules: TokenRules,
    kinds: &mut HashMap<u16, &'static str>,
) -> Visit {
    let kind = node.kind();
    if is_comment(node) || node.is_missing() {
        Visit::Skip
    } else if node.is_named() && is_string(kind) {
        Visit::Emit(NORMALIZED_LIT)
    } else if node.child_count() > 0 {
        Visit::Descend
    } else if rules.skip.contains(&kind) {
        Visit::Skip
    } else if rules.ids.contains(&kind) {
        Visit::Emit(NORMALIZED_ID)
    } else {
        Visit::Emit(leaf_value(node, kinds))
    }
}

/// Move to the next sibling, or to the next sibling of the nearest ancestor
/// that has one. `false` when the walk is done.
fn next_node(cursor: &mut TreeCursor) -> bool {
    while !cursor.goto_next_sibling() {
        if !cursor.goto_parent() {
            return false;
        }
    }
    true
}

/// `kinds` caches the file's interned kind names by kind id.
fn leaf_value(
    node: Node,
    kinds: &mut HashMap<u16, &'static str>,
) -> &'static str {
    let kind = node.kind();
    if !node.is_named() {
        kinds.entry(node.kind_id()).or_insert_with(|| intern(kind))
    } else if kind.contains("identifier") {
        NORMALIZED_ID
    } else if kind.contains("literal")
        || kind.contains("number")
        || kind.contains("integer")
        || kind.contains("float")
    {
        NORMALIZED_LIT
    } else {
        kinds.entry(node.kind_id()).or_insert_with(|| intern(kind))
    }
}

/// `kind` with a `'static` lifetime. Kind names come from the grammars'
/// symbol tables, so the set is small and leaking each once is bounded.
fn intern(kind: &str) -> &'static str {
    static NAMES: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut names = NAMES.get_or_init(Default::default).lock().unwrap();
    match names.get(kind) {
        Some(name) => name,
        None => {
            let name: &'static str = Box::leak(kind.into());
            names.insert(name);
            name
        }
    }
}

fn is_comment(node: Node) -> bool {
    node.kind().contains("comment")
}

/// String nodes are one token: their quotes, escapes and interpolations are
/// children in the tree. Only named nodes: TypeScript's `string` type
/// keyword is an anonymous leaf.
fn is_string(kind: &str) -> bool {
    kind.contains("string") || kind == "char_literal" || kind == "rune_literal"
}
