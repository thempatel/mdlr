//! The calls a unit makes, as the source names the callee: `helper`,
//! `this.save`, `console.log`, `Map` for `new Map()`.
//!
//! A callee is recorded when it is an identifier or a member chain of
//! identifiers rooted at an identifier or `this`; `?.` and a trailing `!`
//! are ignored (`a?.b()` is `a.b`). Computed members (`a[b]()`), `super`
//! calls and tagged templates are not recorded. Nested functions are not
//! walked into.

use super::{first_named_child, is_nested_function};
use crate::syntax::text;
use tree_sitter::Node;

/// The distinct calls in `body`, in source order.
pub(super) fn calls(body: Node, src: &str) -> Vec<String> {
    let mut out = Vec::new();
    collect(body, src, &mut out);
    out
}

fn collect(node: Node, src: &str, out: &mut Vec<String>) {
    if is_nested_function(node.kind()) {
        return;
    }
    let callee = match node.kind() {
        "call_expression" if !is_tagged_template(node) => {
            node.child_by_field_name("function").map(generic_callee)
        }
        "new_expression" => node.child_by_field_name("constructor"),
        _ => None,
    };
    if let Some(name) = callee.and_then(|c| callee_name(c, src))
        && !out.contains(&name)
    {
        out.push(name);
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect(child, src, out);
    }
}

/// The callee of a call with type arguments. tree-sitter parses
/// `await f<T>(x)`, `!f<T>(x)` and `a + f<T>(x)` as calls of `await f`,
/// `!f` and `a + f`; the callee is the rightmost operand.
fn generic_callee(function: Node) -> Node {
    let operand = match function.kind() {
        "await_expression" | "unary_expression" => {
            let last = function.named_child_count().saturating_sub(1);
            function.named_child(last as u32)
        }
        "binary_expression" => function.child_by_field_name("right"),
        _ => None,
    };
    operand.map_or(function, generic_callee)
}

fn is_tagged_template(call: Node) -> bool {
    call.child_by_field_name("arguments")
        .is_some_and(|a| a.kind() == "template_string")
}

fn callee_name(callee: Node, src: &str) -> Option<String> {
    match callee.kind() {
        "identifier" => Some(text(callee, src).to_string()),
        "member_expression" => {
            let object =
                object_name(callee.child_by_field_name("object")?, src)?;
            let property = callee.child_by_field_name("property")?;
            let property = match property.kind() {
                "property_identifier" => text(property, src),
                "private_property_identifier" => {
                    text(property, src).trim_start_matches('#')
                }
                _ => return None,
            };
            Some(format!("{object}.{property}"))
        }
        "non_null_expression" => callee_name(first_named_child(callee)?, src),
        _ => None,
    }
}

/// The object of a member callee: an identifier, `this`, or a member chain
/// of plain property names on one of those.
fn object_name(node: Node, src: &str) -> Option<String> {
    match node.kind() {
        "identifier" | "this" => Some(text(node, src).to_string()),
        "member_expression" => {
            let object =
                object_name(node.child_by_field_name("object")?, src)?;
            let property = node.child_by_field_name("property")?;
            (property.kind() == "property_identifier")
                .then(|| format!("{object}.{}", text(property, src)))
        }
        _ => None,
    }
}
