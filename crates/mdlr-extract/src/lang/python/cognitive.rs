//! Cognitive complexity of a function body.
//!
//! `if`, `for`, `while`, `match`, each `except` and each conditional
//! expression score 1 plus the nesting depth; `elif` and `else` score 1; each
//! `and`/`or` scores 1. Branch bodies, `with` bodies and lambda bodies nest
//! one level deeper. Expressions are scored only where they are statement
//! values (expression statements, `return`, assignment values) and `if` and
//! `while` conditions; inside them only conditional expressions, boolean
//! operators, calls (callee and positional arguments) and lambdas are
//! followed. Nested definitions count toward their own units.

use super::{assigned_value, children, positional_args, unparen};
use tree_sitter::Node;

pub(super) fn block(block: Node, nesting: usize) -> usize {
    children(block).into_iter().map(|s| stmt(s, nesting)).sum()
}

fn field_block(node: Node, field: &str, nesting: usize) -> usize {
    node.child_by_field_name(field).map_or(0, |b| block(b, nesting))
}

fn field_expr(node: Node, field: &str, nesting: usize) -> usize {
    node.child_by_field_name(field).map_or(0, |e| expr(e, nesting))
}

/// The body of an `else` clause.
fn else_block(node: Node, nesting: usize) -> usize {
    node.child_by_field_name("alternative")
        .map_or(0, |e| field_block(e, "body", nesting))
}

/// The block child of a clause that has no `body` field (`except`,
/// `finally`).
fn clause_block(clause: Node, nesting: usize) -> usize {
    children(clause)
        .into_iter()
        .find(|c| c.kind() == "block")
        .map_or(0, |b| block(b, nesting))
}

fn stmt(node: Node, nesting: usize) -> usize {
    match node.kind() {
        "if_statement" => {
            let mut score = 1 + nesting;
            score += field_expr(node, "condition", nesting);
            score += field_block(node, "consequence", nesting + 1);
            let mut cursor = node.walk();
            for clause in
                node.children_by_field_name("alternative", &mut cursor)
            {
                score += 1;
                if clause.kind() == "elif_clause" {
                    score += field_expr(clause, "condition", nesting);
                    score += field_block(clause, "consequence", nesting + 1);
                } else {
                    score += field_block(clause, "body", nesting + 1);
                }
            }
            score
        }
        "for_statement" => {
            1 + nesting
                + field_block(node, "body", nesting + 1)
                + else_block(node, nesting + 1)
        }
        "while_statement" => {
            1 + nesting
                + field_expr(node, "condition", nesting)
                + field_block(node, "body", nesting + 1)
                + else_block(node, nesting + 1)
        }
        "try_statement" => {
            let mut score = field_block(node, "body", nesting);
            for clause in children(node) {
                score += match clause.kind() {
                    "except_clause" => {
                        1 + nesting + clause_block(clause, nesting + 1)
                    }
                    "else_clause" => field_block(clause, "body", nesting),
                    "finally_clause" => clause_block(clause, nesting),
                    _ => 0,
                };
            }
            score
        }
        "match_statement" => {
            let mut score = 1 + nesting;
            if let Some(body) = node.child_by_field_name("body") {
                for case in children(body) {
                    score += field_block(case, "consequence", nesting + 1);
                }
            }
            score
        }
        "with_statement" => field_block(node, "body", nesting + 1),
        "expression_statement" => match children(node).as_slice() {
            [e] if matches!(
                e.kind(),
                "assignment" | "augmented_assignment"
            ) =>
            {
                assigned_value(*e).map_or(0, |v| expr(v, nesting))
            }
            [e] => expr(*e, nesting),
            // `a, b` is a tuple, which scores nothing.
            _ => 0,
        },
        "return_statement" => {
            children(node).first().map_or(0, |e| expr(*e, nesting))
        }
        _ => 0,
    }
}

fn expr(node: Node, nesting: usize) -> usize {
    let node = unparen(node);
    match node.kind() {
        "conditional_expression" => {
            // `body if test else orelse`
            let parts = children(node);
            let part = |i: usize, nesting: usize| {
                parts.get(i).map_or(0, |e| expr(*e, nesting))
            };
            1 + nesting
                + part(1, nesting)
                + part(0, nesting + 1)
                + part(2, nesting + 1)
        }
        "boolean_operator" => {
            1 + field_expr(node, "left", nesting)
                + field_expr(node, "right", nesting)
        }
        "call" => {
            field_expr(node, "function", nesting)
                + positional_args(node)
                    .into_iter()
                    .map(|a| expr(a, nesting))
                    .sum::<usize>()
        }
        "lambda" => field_expr(node, "body", nesting + 1),
        _ => 0,
    }
}
