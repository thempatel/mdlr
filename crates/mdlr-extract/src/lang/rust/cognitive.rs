//! Cognitive complexity (SonarSource formulation) of a function body.
//!
//! Each `if`, `else if`, `match`, `for`, `while` and `loop` adds
//! `1 + nesting`; a plain `else` adds 1; each `&&` / `||` adds 1. Branch
//! bodies, match arms, loop bodies and closures nest one level deeper.
//! Nesting only carries through blocks, statements, conditions, boolean
//! operators and the constructs above: any other expression (a call, a method
//! call, `?`, `return`, an assignment, ...) walks its operands at nesting 0.
//! Macro arguments are token trees and are not walked; neither are nested
//! items or the `else` block of `let ... else`.

use tree_sitter::Node;

pub(super) fn cognitive_complexity(body: Node) -> usize {
    let mut score = 0;
    walk_block(body, 0, &mut score);
    score
}

/// The statements and tail expression of a block, at `nesting`.
fn walk_block(block: Node, nesting: usize, score: &mut usize) {
    let mut cursor = block.walk();
    for child in block.named_children(&mut cursor) {
        match child.kind() {
            "let_declaration" => {
                if let Some(value) = child.child_by_field_name("value") {
                    walk_expr(value, nesting, score);
                }
            }
            "expression_statement" => {
                if let Some(expr) = child.named_child(0) {
                    walk_expr(expr, nesting, score);
                }
            }
            kind if is_expression(kind) => walk_expr(child, nesting, score),
            _ => {}
        }
    }
}

fn walk_expr(node: Node, nesting: usize, score: &mut usize) {
    match node.kind() {
        "if_expression" => walk_if(node, nesting, score),
        "match_expression" => {
            *score += 1 + nesting;
            if let Some(value) = node.child_by_field_name("value") {
                walk_expr(value, nesting, score);
            }
            let Some(body) = node.child_by_field_name("body") else {
                return;
            };
            let mut cursor = body.walk();
            for arm in body.named_children(&mut cursor) {
                if arm.kind() != "match_arm" {
                    continue;
                }
                let guard = arm
                    .child_by_field_name("pattern")
                    .and_then(|p| p.child_by_field_name("condition"));
                if let Some(guard) = guard {
                    walk_condition(guard, nesting + 1, score);
                }
                if let Some(value) = arm.child_by_field_name("value") {
                    walk_expr(value, nesting + 1, score);
                }
            }
        }
        "for_expression" => {
            *score += 1 + nesting;
            if let Some(value) = node.child_by_field_name("value") {
                walk_expr(value, nesting, score);
            }
            if let Some(body) = node.child_by_field_name("body") {
                walk_block(body, nesting + 1, score);
            }
        }
        "while_expression" => {
            *score += 1 + nesting;
            if let Some(cond) = node.child_by_field_name("condition") {
                walk_condition(cond, nesting, score);
            }
            if let Some(body) = node.child_by_field_name("body") {
                walk_block(body, nesting + 1, score);
            }
        }
        "loop_expression" => {
            *score += 1 + nesting;
            if let Some(body) = node.child_by_field_name("body") {
                walk_block(body, nesting + 1, score);
            }
        }
        "block" => walk_block(node, nesting, score),
        "unsafe_block" | "async_block" | "const_block" | "try_block"
        | "gen_block" => {
            let block = node.child_by_field_name("body").or_else(|| {
                let mut cursor = node.walk();

                node.named_children(&mut cursor).find(|c| c.kind() == "block")
            });
            if let Some(block) = block {
                walk_block(block, nesting, score);
            }
        }
        "closure_expression" => {
            if let Some(body) = node.child_by_field_name("body") {
                walk_expr(body, nesting + 1, score);
            }
        }
        "binary_expression" => {
            let op = node.child_by_field_name("operator").map(|o| o.kind());
            if matches!(op, Some("&&" | "||")) {
                *score += 1;
            }
            walk_children(node, nesting, score);
        }
        "call_expression" => {
            if let Some(function) = node.child_by_field_name("function") {
                walk_callee(function, score);
            }
            if let Some(args) = node.child_by_field_name("arguments") {
                walk_children(args, 0, score);
            }
        }
        "field_expression" => {
            if let Some(value) = node.child_by_field_name("value") {
                walk_expr(value, 0, score);
            }
        }
        "struct_expression" => {
            let Some(body) = node.child_by_field_name("body") else {
                return;
            };
            let mut cursor = body.walk();
            for field in body.named_children(&mut cursor) {
                match field.kind() {
                    "field_initializer" => {
                        if let Some(v) = field.child_by_field_name("value") {
                            walk_expr(v, 0, score);
                        }
                    }
                    "base_field_initializer" => walk_children(field, 0, score),
                    _ => {}
                }
            }
        }
        "type_cast_expression" => {
            if let Some(value) = node.child_by_field_name("value") {
                walk_expr(value, 0, score);
            }
        }
        "reference_expression" => {
            if let Some(value) = node.child_by_field_name("value") {
                walk_expr(value, 0, score);
            }
        }
        "assignment_expression"
        | "compound_assignment_expr"
        | "index_expression"
        | "unary_expression"
        | "return_expression"
        | "break_expression"
        | "parenthesized_expression"
        | "tuple_expression"
        | "array_expression"
        | "await_expression"
        | "try_expression"
        | "yield_expression"
        | "range_expression" => walk_children(node, 0, score),
        _ => {}
    }
}

/// The callee of a call. A method call's receiver is walked like any operand;
/// a path callee is a leaf.
fn walk_callee(function: Node, score: &mut usize) {
    if function.kind() == "generic_function" {
        if let Some(inner) = function.child_by_field_name("function")
            && inner.kind() == "field_expression"
        {
            walk_expr(inner, 0, score);
        }
        return;
    }
    walk_expr(function, 0, score);
}

/// The condition of an `if`, `while` or match guard. In a `let` condition
/// only the scrutinee is walked, at nesting 0; a chain of `let`s and
/// expressions adds 1 per `&&`.
fn walk_condition(cond: Node, nesting: usize, score: &mut usize) {
    match cond.kind() {
        "let_condition" => {
            if let Some(value) = cond.child_by_field_name("value") {
                walk_expr(value, 0, score);
            }
        }
        "let_chain" => {
            let mut cursor = cond.walk();
            let parts: Vec<Node> = cond
                .named_children(&mut cursor)
                .filter(|c| {
                    c.kind() == "let_condition" || is_expression(c.kind())
                })
                .collect();
            *score += parts.len().saturating_sub(1);
            for part in parts {
                walk_condition(part, nesting, score);
            }
        }
        _ => walk_expr(cond, nesting, score),
    }
}

fn walk_if(node: Node, nesting: usize, score: &mut usize) {
    *score += 1 + nesting;
    if let Some(cond) = node.child_by_field_name("condition") {
        walk_condition(cond, nesting, score);
    }
    if let Some(then) = node.child_by_field_name("consequence") {
        walk_block(then, nesting + 1, score);
    }
    let Some(alt) = node.child_by_field_name("alternative") else {
        return;
    };
    let mut cursor = alt.walk();
    let branch = alt
        .named_children(&mut cursor)
        .find(|c| matches!(c.kind(), "block" | "if_expression"));
    match branch {
        Some(elif) if elif.kind() == "if_expression" => {
            walk_if(elif, nesting, score)
        }
        Some(block) => {
            *score += 1;
            walk_block(block, nesting + 1, score);
        }
        None => {}
    }
}

/// Walk every expression child of `node` at `nesting`.
fn walk_children(node: Node, nesting: usize, score: &mut usize) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if is_expression(child.kind()) {
            walk_expr(child, nesting, score);
        }
    }
}

pub(super) fn is_expression(kind: &str) -> bool {
    matches!(
        kind,
        "array_expression"
            | "assignment_expression"
            | "async_block"
            | "await_expression"
            | "binary_expression"
            | "block"
            | "break_expression"
            | "call_expression"
            | "closure_expression"
            | "compound_assignment_expr"
            | "const_block"
            | "continue_expression"
            | "field_expression"
            | "for_expression"
            | "gen_block"
            | "generic_function"
            | "identifier"
            | "if_expression"
            | "index_expression"
            | "loop_expression"
            | "macro_invocation"
            | "match_expression"
            | "metavariable"
            | "parenthesized_expression"
            | "range_expression"
            | "reference_expression"
            | "return_expression"
            | "scoped_identifier"
            | "self"
            | "struct_expression"
            | "try_block"
            | "try_expression"
            | "tuple_expression"
            | "type_cast_expression"
            | "unary_expression"
            | "unit_expression"
            | "unsafe_block"
            | "while_expression"
            | "yield_expression"
            | "boolean_literal"
            | "char_literal"
            | "float_literal"
            | "integer_literal"
            | "raw_string_literal"
            | "string_literal"
    )
}
