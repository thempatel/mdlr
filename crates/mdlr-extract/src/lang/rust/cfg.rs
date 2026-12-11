//! `#[cfg(...)]` evaluation.
//!
//! Predicates are evaluated for the host target with every cargo feature on
//! and without `test`: feature-gated code is analyzed, `#[cfg(test)]` code
//! and code for other platforms is left out, and each item has one active
//! definition.

use crate::syntax::text;
use tree_sitter::Node;

/// Whether every `#[cfg(...)]` attribute on `item` holds. Attributes are the
/// item's preceding `attribute_item` siblings (comments may sit between).
pub(super) fn is_active(item: Node, src: &str) -> bool {
    let mut prev = item.prev_sibling();
    while let Some(node) = prev {
        match node.kind() {
            "attribute_item" => {
                if let Some(pred) = cfg_predicate(node, src)
                    && !eval_tree(pred, src)
                {
                    return false;
                }
            }
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        prev = node.prev_sibling();
    }
    true
}

/// Whether the `#![cfg(...)]` inner attributes at the top of a file (or
/// inline module body) all hold.
pub(super) fn inner_attrs_active(container: Node, src: &str) -> bool {
    let mut cursor = container.walk();
    for child in container.named_children(&mut cursor) {
        match child.kind() {
            "inner_attribute_item" => {
                if let Some(pred) = cfg_predicate(child, src)
                    && !eval_tree(pred, src)
                {
                    return false;
                }
            }
            "line_comment" | "block_comment" | "attribute_item" => {}
            _ => break,
        }
    }
    true
}

/// For each of `siblings`, whether the `#[cfg]` attributes before it hold:
/// [`is_active`] for a whole list at once.
pub(super) fn active_flags(siblings: &[Node], src: &str) -> Vec<bool> {
    let mut flags = Vec::with_capacity(siblings.len());
    let mut holds = true;
    for node in siblings {
        flags.push(holds);
        match node.kind() {
            "attribute_item" => {
                if let Some(pred) = cfg_predicate(*node, src) {
                    holds &= eval_tree(pred, src);
                }
            }
            "line_comment" | "block_comment" => {}
            _ => holds = true,
        }
    }
    flags
}

/// The argument token tree of a `cfg` attribute, `(...)` included.
fn cfg_predicate<'a>(attr_item: Node<'a>, src: &str) -> Option<Node<'a>> {
    let attr = attr_item.named_child(0)?;
    let name = attr.named_child(0)?;
    if text(name, src) != "cfg" {
        return None;
    }
    attr.child_by_field_name("arguments")
}

/// Evaluate a `(predicate)` token tree.
pub(super) fn eval_tree(tree: Node, src: &str) -> bool {
    let tokens = inner_tokens(tree);
    let preds = split_commas(&tokens, src);
    match preds.as_slice() {
        [pred] => eval(pred, src),
        _ => true,
    }
}

/// The children of a token tree without its delimiters.
fn inner_tokens(tree: Node) -> Vec<Node> {
    let mut cursor = tree.walk();
    let children: Vec<Node> = tree.children(&mut cursor).collect();
    let n = children.len();
    if n < 2 {
        return Vec::new();
    }
    children[1..n - 1].to_vec()
}

fn split_commas<'a>(tokens: &[Node<'a>], src: &str) -> Vec<Vec<Node<'a>>> {
    let mut out = Vec::new();
    let mut cur = Vec::new();
    for &t in tokens {
        if !t.is_named() && text(t, src) == "," {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(t);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Evaluate one predicate: `name`, `name = "value"`, `all(..)`, `any(..)` or
/// `not(..)`. Anything unparsable counts as true.
fn eval(tokens: &[Node], src: &str) -> bool {
    match tokens {
        [name] if name.kind() == "identifier" => atom(text(*name, src)),
        [name, eq, value]
            if name.kind() == "identifier" && text(*eq, src) == "=" =>
        {
            let value = text(*value, src).trim_matches('"');
            key_value(text(*name, src), value)
        }
        [name, args] if args.kind() == "token_tree" => {
            let preds = split_commas(&inner_tokens(*args), src);
            match text(*name, src) {
                "all" => preds.iter().all(|p| eval(p, src)),
                "any" => preds.iter().any(|p| eval(p, src)),
                "not" => preds.len() != 1 || !eval(&preds[0], src),
                _ => true,
            }
        }
        _ => true,
    }
}

fn atom(name: &str) -> bool {
    match name {
        "unix" => cfg!(unix),
        "windows" => cfg!(windows),
        "debug_assertions" | "rust_analyzer" => true,
        _ => false,
    }
}

fn key_value(key: &str, value: &str) -> bool {
    match key {
        "target_os" => value == std::env::consts::OS,
        "target_family" => value == std::env::consts::FAMILY,
        "target_arch" => value == std::env::consts::ARCH,
        "target_pointer_width" => {
            value
                == if cfg!(target_pointer_width = "64") { "64" } else { "32" }
        }
        "target_endian" => {
            value
                == if cfg!(target_endian = "little") {
                    "little"
                } else {
                    "big"
                }
        }
        "target_vendor" => {
            value
                == if cfg!(target_vendor = "apple") {
                    "apple"
                } else {
                    "unknown"
                }
        }
        "target_env" => value == host_env(),
        "target_has_atomic" => {
            matches!(value, "8" | "16" | "32" | "64" | "ptr")
        }
        "panic" => value == "unwind",
        "feature" => true,
        "target_feature" => host_feature(value),
        _ => false,
    }
}

fn host_env() -> &'static str {
    if cfg!(target_env = "gnu") {
        "gnu"
    } else if cfg!(target_env = "musl") {
        "musl"
    } else if cfg!(target_env = "msvc") {
        "msvc"
    } else {
        ""
    }
}

fn host_feature(name: &str) -> bool {
    match name {
        "neon" | "fp" => cfg!(target_feature = "neon"),
        "aes" => cfg!(target_feature = "aes"),
        "sha2" => cfg!(target_feature = "sha2"),
        "crc" => cfg!(target_feature = "crc"),
        "sse" => cfg!(target_feature = "sse"),
        "sse2" => cfg!(target_feature = "sse2"),
        "sse3" => cfg!(target_feature = "sse3"),
        "ssse3" => cfg!(target_feature = "ssse3"),
        "sse4.1" => cfg!(target_feature = "sse4.1"),
        "sse4.2" => cfg!(target_feature = "sse4.2"),
        "avx" => cfg!(target_feature = "avx"),
        "avx2" => cfg!(target_feature = "avx2"),
        "popcnt" => cfg!(target_feature = "popcnt"),
        _ => false,
    }
}
