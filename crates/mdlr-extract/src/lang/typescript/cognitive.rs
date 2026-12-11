//! Cognitive complexity of a unit's body.
//!
//! - `if`, `switch`, loops, ternaries and `catch`: +1, plus the nesting
//!   depth. Their bodies (and a ternary's branches) are one level deeper;
//!   their conditions are not.
//! - `else`: +1, no nesting penalty. `else if` adds nothing itself; the
//!   nested `if` scores at the same depth as the first.
//! - each `&&` and `||`: +1.
//!
//! Nested functions are not counted; class and object methods inside the
//! body are.

use super::{first_named_child, is_nested_function};
use tree_sitter::Node;

pub(super) fn cognitive(body: Node) -> usize {
    let mut score = 0;
    visit(body, 0, &mut score);
    score
}

fn visit(node: Node, nesting: usize, score: &mut usize) {
    let kind = node.kind();
    if is_nested_function(kind) {
        return;
    }
    // Children scored one level deeper; `skip` are not scored at all.
    let (nested, skip): (&[&str], &[&str]) = match kind {
        "if_statement" => {
            *score += 1 + nesting;
            if let Some(c) = node.child_by_field_name("condition") {
                visit(c, nesting, score);
            }
            if let Some(c) = node.child_by_field_name("consequence") {
                visit(c, nesting + 1, score);
            }
            let alternative = node
                .child_by_field_name("alternative")
                .and_then(first_named_child);
            if let Some(alt) = alternative {
                if alt.kind() == "if_statement" {
                    visit(alt, nesting, score);
                } else {
                    *score += 1;
                    visit(alt, nesting + 1, score);
                }
            }
            return;
        }
        "switch_statement" | "for_statement" | "while_statement"
        | "do_statement" => {
            *score += 1 + nesting;
            (&["body"], &[])
        }
        "for_in_statement" => {
            *score += 1 + nesting;
            (&["body"], &["left"])
        }
        "ternary_expression" => {
            *score += 1 + nesting;
            (&["consequence", "alternative"], &[])
        }
        "catch_clause" => {
            *score += 1 + nesting;
            (&["body"], &["parameter", "type"])
        }
        "binary_expression" => {
            let operator = node.child_by_field_name("operator");
            if operator.is_some_and(|o| matches!(o.kind(), "&&" | "||")) {
                *score += 1;
            }
            (&[], &[])
        }
        _ => (&[], &[]),
    };
    let mut cursor = node.walk();
    for (i, child) in node.children(&mut cursor).enumerate() {
        let field = node.field_name_for_child(i as u32);
        if field.is_some_and(|f| skip.contains(&f)) {
            continue;
        }
        let deeper = field.is_some_and(|f| nested.contains(&f));
        visit(child, nesting + usize::from(deeper), score);
    }
}
