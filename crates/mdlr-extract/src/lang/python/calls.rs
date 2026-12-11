//! Call text of a function body.
//!
//! A call is recorded as its callee's dotted name (`foo`, `os.path.join`),
//! with `self.m` written `Self.m`; callees that are not plain names, such as
//! `f()()` or `x[0]()`, are not recorded. Calls are collected from statement
//! values, conditions, loop iterables, `with` items, `raise`, `assert` and
//! `match` subjects. Keyword arguments, comprehensions, lambdas, f-strings,
//! decorators and nested definitions are not searched.

use super::{assigned_value, children, positional_args, unparen};
use crate::syntax::text;
use tree_sitter::Node;

pub(super) fn block(block: Node, src: &str) -> Vec<String> {
    let mut calls = Calls { src, out: Vec::new() };
    calls.block(block);
    calls.out
}

struct Calls<'a> {
    src: &'a str,
    out: Vec<String>,
}

impl Calls<'_> {
    fn block(&mut self, block: Node) {
        for stmt in children(block) {
            self.stmt(stmt);
        }
    }

    fn field_block(&mut self, node: Node, field: &str) {
        if let Some(b) = node.child_by_field_name(field) {
            self.block(b);
        }
    }

    fn field_expr(&mut self, node: Node, field: &str) {
        if let Some(e) = node.child_by_field_name(field) {
            self.expr(e);
        }
    }

    /// The body of an `else` clause.
    fn else_block(&mut self, node: Node) {
        if let Some(clause) = node.child_by_field_name("alternative") {
            self.field_block(clause, "body");
        }
    }

    /// The block child of a clause that has no `body` field (`except`,
    /// `finally`).
    fn clause_block(&mut self, clause: Node) {
        if let Some(b) =
            children(clause).into_iter().find(|c| c.kind() == "block")
        {
            self.block(b);
        }
    }

    fn stmt(&mut self, node: Node) {
        match node.kind() {
            "expression_statement" => {
                for e in children(node) {
                    if matches!(
                        e.kind(),
                        "assignment" | "augmented_assignment"
                    ) {
                        if let Some(v) = assigned_value(e) {
                            self.expr(v);
                        }
                    } else {
                        self.expr(e);
                    }
                }
            }
            "return_statement" | "assert_statement" => {
                for e in children(node) {
                    self.expr(e);
                }
            }
            "raise_statement" => {
                let cause = node.child_by_field_name("cause");
                if let Some(&e) = children(node).first()
                    && Some(e) != cause
                {
                    self.expr(e);
                }
            }
            "if_statement" => {
                self.field_expr(node, "condition");
                self.field_block(node, "consequence");
                let mut cursor = node.walk();
                for clause in
                    node.children_by_field_name("alternative", &mut cursor)
                {
                    if clause.kind() == "elif_clause" {
                        self.field_expr(clause, "condition");
                        self.field_block(clause, "consequence");
                    } else {
                        self.field_block(clause, "body");
                    }
                }
            }
            "for_statement" => {
                self.field_expr(node, "right");
                self.field_block(node, "body");
                self.else_block(node);
            }
            "while_statement" => {
                self.field_expr(node, "condition");
                self.field_block(node, "body");
                self.else_block(node);
            }
            "try_statement" => {
                self.field_block(node, "body");
                for clause in children(node) {
                    match clause.kind() {
                        "except_clause" | "finally_clause" => {
                            self.clause_block(clause);
                        }
                        "else_clause" => self.field_block(clause, "body"),
                        _ => {}
                    }
                }
            }
            "match_statement" => {
                let mut cursor = node.walk();
                for subject in
                    node.children_by_field_name("subject", &mut cursor)
                {
                    self.expr(subject);
                }
                if let Some(body) = node.child_by_field_name("body") {
                    for case in children(body) {
                        self.field_block(case, "consequence");
                    }
                }
            }
            "with_statement" => {
                for clause in children(node) {
                    if clause.kind() != "with_clause" {
                        continue;
                    }
                    for item in children(clause) {
                        let Some(mut value) =
                            item.child_by_field_name("value")
                        else {
                            continue;
                        };
                        // `with open(p) as f` parses as an `as_pattern`.
                        if value.kind() == "as_pattern" {
                            match children(value).first() {
                                Some(&e) => value = e,
                                None => continue,
                            }
                        }
                        self.expr(value);
                    }
                }
                self.field_block(node, "body");
            }
            _ => {}
        }
    }

    fn expr(&mut self, node: Node) {
        let node = unparen(node);
        match node.kind() {
            "call" => {
                let Some(function) = node.child_by_field_name("function")
                else {
                    return;
                };
                if let Some(name) = self.callee(unparen(function))
                    && !self.out.contains(&name)
                {
                    self.out.push(name);
                }
                for arg in positional_args(node) {
                    self.expr(arg);
                }
                self.expr(function);
            }
            "boolean_operator" | "binary_operator" => {
                self.field_expr(node, "left");
                self.field_expr(node, "right");
            }
            "unary_operator" | "not_operator" => {
                self.field_expr(node, "argument")
            }
            "conditional_expression" => {
                // `body if test else orelse`, visited test first.
                let parts = children(node);
                for i in [1, 0, 2] {
                    if let Some(&e) = parts.get(i) {
                        self.expr(e);
                    }
                }
            }
            "attribute" => self.field_expr(node, "object"),
            "subscript" => {
                self.field_expr(node, "value");
                let mut cursor = node.walk();
                for s in node.children_by_field_name("subscript", &mut cursor)
                {
                    self.expr(s);
                }
            }
            "comparison_operator"
            | "list_splat"
            | "dictionary_splat"
            | "await"
            | "yield"
            | "list"
            | "set"
            | "tuple"
            | "expression_list" => {
                for e in children(node) {
                    self.expr(e);
                }
            }
            "dictionary" => {
                for item in children(node) {
                    if item.kind() == "pair" {
                        self.field_expr(item, "key");
                        self.field_expr(item, "value");
                    } else {
                        self.expr(item);
                    }
                }
            }
            _ => {}
        }
    }

    /// `foo` → `foo`, `a.b.c` → `a.b.c`, `self.m` → `Self.m`.
    fn callee(&self, function: Node) -> Option<String> {
        match function.kind() {
            "identifier" => Some(text(function, self.src).to_string()),
            "attribute" => {
                let object =
                    self.dotted(function.child_by_field_name("object")?)?;
                let attr =
                    text(function.child_by_field_name("attribute")?, self.src);
                if object == "self" {
                    Some(format!("Self.{attr}"))
                } else {
                    Some(format!("{object}.{attr}"))
                }
            }
            _ => None,
        }
    }

    fn dotted(&self, node: Node) -> Option<String> {
        let node = unparen(node);
        match node.kind() {
            "identifier" => Some(text(node, self.src).to_string()),
            "attribute" => {
                let object =
                    self.dotted(node.child_by_field_name("object")?)?;
                let attr =
                    text(node.child_by_field_name("attribute")?, self.src);
                Some(format!("{object}.{attr}"))
            }
            _ => None,
        }
    }
}
