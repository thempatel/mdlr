//! Cognitive complexity of a unit's body.
//!
//! - `if`, `switch`, loops, ternaries and `catch`: +1, plus the nesting
//!   depth. Their bodies are one level deeper; their conditions are not.
//! - `else`: +1, no nesting penalty. `else if` adds nothing itself; the
//!   nested `if` scores at the same depth as the first.
//! - `guard`: +1, no nesting penalty, since it exists to avoid nesting.
//!   `guard let self else { ... }` adds nothing: escaping closures need it.
//! - each `&&` and `||`: +1.
//!
//! Closures count toward the unit at the current depth. SwiftUI views and
//! completion handlers are closures several levels deep, and that nesting is
//! layout, not control flow. Nested functions and types are not counted.

use super::is_nested_unit;
use crate::syntax::text;
use tree_sitter::Node;

pub(super) fn cognitive(body: Node, src: &str) -> usize {
    visit(body, 0, src)
}

fn visit(node: Node, nesting: usize, src: &str) -> usize {
    let kind = node.kind();
    if is_nested_unit(kind) {
        return 0;
    }
    let own = match kind {
        "if_statement" => 1 + nesting + usize::from(has_plain_else(node)),
        "switch_statement"
        | "for_statement"
        | "while_statement"
        | "repeat_while_statement"
        | "catch_block"
        | "ternary_expression" => 1 + nesting,
        "guard_statement" => usize::from(!only_unwraps_self(node, src)),
        "conjunction_expression" | "disjunction_expression" => 1,
        _ => 0,
    };
    let mut cursor = node.walk();
    let children: usize = node
        .children(&mut cursor)
        .enumerate()
        .map(|(i, child)| {
            let field = node.field_name_for_child(i as u32);
            let deeper = is_branch(kind, child.kind(), field);
            visit(child, nesting + usize::from(deeper), src)
        })
        .sum();
    own + children
}

/// Whether a child is the body or a branch of its parent.
fn is_branch(parent: &str, child: &str, field: Option<&str>) -> bool {
    match parent {
        "ternary_expression" => {
            matches!(field, Some("if_true" | "if_false"))
        }
        "if_statement"
        | "guard_statement"
        | "for_statement"
        | "while_statement"
        | "repeat_while_statement"
        | "switch_entry"
        | "catch_block" => child == "statements",
        _ => false,
    }
}

/// Whether an `if` ends in an `else` that is not an `else if`.
fn has_plain_else(node: Node) -> bool {
    let mut cursor = node.walk();
    let mut from_else =
        node.children(&mut cursor).skip_while(|c| c.kind() != "else");
    from_else.next().is_some()
        && !from_else.any(|c| c.kind() == "if_statement")
}

/// `guard let self else` and `guard let self = self else`.
fn only_unwraps_self(guard: Node, src: &str) -> bool {
    let mut cursor = guard.walk();
    let condition: Vec<Node> = guard
        .children(&mut cursor)
        .take_while(|c| c.kind() != "else")
        .filter(|c| c.is_named())
        .collect();
    let binds_self = guard
        .child_by_field_name("bound_identifier")
        .is_some_and(|n| text(n, src) == "self");
    binds_self
        && match condition.as_slice() {
            [_, _] => true,
            [_, _, value] => value.kind() == "self_expression",
            _ => false,
        }
}
