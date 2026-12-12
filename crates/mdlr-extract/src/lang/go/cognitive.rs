//! Cognitive complexity of a Go function body (SonarSource formulation).
//!
//! `if`, `for`, `switch`, type switches and `select` add 1 plus the current
//! nesting; `else if` adds 1 plus the nesting of its `if`, a plain `else`
//! adds 1. Each `&&` and `||` adds 1. Closures are folded into the enclosing
//! function at the current nesting. Only the parts of statements listed in
//! `stmt` are visited: `if`/`switch` initializers, `for` init/post clauses,
//! range expressions, case expressions and the called function of `go` and
//! `defer` are not.

use tree_sitter::Node;

pub(super) fn cognitive(body: Node) -> usize {
    let mut v = Visitor { score: 0, nesting: 0 };
    v.block(body);
    v.score
}

struct Visitor {
    score: usize,
    nesting: usize,
}

/// The statements of a `block` or of a case clause (through its
/// `statement_list`).
fn statements(node: Node) -> Vec<Node> {
    let mut out = Vec::new();
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind() == "statement_list" {
            let mut inner = child.walk();
            out.extend(child.named_children(&mut inner));
        }
    }
    out
}

impl Visitor {
    fn block(&mut self, block: Node) {
        for stmt in statements(block) {
            self.stmt(stmt);
        }
    }

    fn nested_block(&mut self, block: Option<Node>) {
        self.nesting += 1;
        if let Some(block) = block {
            self.block(block);
        }
        self.nesting -= 1;
    }

    fn stmt(&mut self, stmt: Node) {
        match stmt.kind() {
            "if_statement" => self.if_stmt(stmt),
            "for_statement" => {
                self.score += 1 + self.nesting;
                let mut cursor = stmt.walk();
                for child in stmt.named_children(&mut cursor) {
                    match child.kind() {
                        "for_clause" => {
                            self.expr(child.child_by_field_name("condition"))
                        }
                        "range_clause" | "block" | "comment" => {}
                        _ => self.expr(Some(child)),
                    }
                }
                self.nested_block(stmt.child_by_field_name("body"));
            }
            "expression_switch_statement" => {
                self.score += 1 + self.nesting;
                self.expr(stmt.child_by_field_name("value"));
                self.clauses(stmt);
            }
            "type_switch_statement" | "select_statement" => {
                self.score += 1 + self.nesting;
                self.clauses(stmt);
            }
            "block" => self.block(stmt),
            "expression_statement" => self.expr(stmt.named_child(0)),
            "assignment_statement" | "short_var_declaration" => {
                self.expr(stmt.child_by_field_name("right"))
            }
            "return_statement" => self.expr(stmt.named_child(0)),
            "var_declaration" | "const_declaration" => self.value_specs(stmt),
            "go_statement" | "defer_statement" => {
                if let Some(call) = stmt.named_child(0) {
                    self.call_args(call);
                }
            }
            "send_statement" => self.expr(stmt.child_by_field_name("value")),
            "labeled_statement" => {
                let mut cursor = stmt.walk();
                for child in stmt.named_children(&mut cursor) {
                    if child.kind() != "label_name" {
                        self.stmt(child);
                    }
                }
            }
            _ => {}
        }
    }

    fn if_stmt(&mut self, stmt: Node) {
        self.score += 1 + self.nesting;
        self.expr(stmt.child_by_field_name("condition"));
        self.nested_block(stmt.child_by_field_name("consequence"));
        match stmt.child_by_field_name("alternative") {
            Some(alt) if alt.kind() == "if_statement" => self.if_stmt(alt),
            Some(alt) => {
                self.score += 1;
                self.nested_block(Some(alt));
            }
            None => {}
        }
    }

    /// The bodies of a switch's or select's case clauses, one level deeper.
    fn clauses(&mut self, stmt: Node) {
        self.nesting += 1;
        let mut cursor = stmt.walk();
        for clause in stmt.named_children(&mut cursor) {
            if matches!(
                clause.kind(),
                "expression_case"
                    | "default_case"
                    | "type_case"
                    | "communication_case"
            ) {
                for s in statements(clause) {
                    self.stmt(s);
                }
            }
        }
        self.nesting -= 1;
    }

    /// The values of `var` and `const` specs declared in a function.
    fn value_specs(&mut self, decl: Node) {
        let mut cursor = decl.walk();
        for spec in decl.named_children(&mut cursor) {
            match spec.kind() {
                "var_spec" | "const_spec" => {
                    self.expr(spec.child_by_field_name("value"))
                }
                "var_spec_list" => self.value_specs(spec),
                _ => {}
            }
        }
    }

    /// The arguments of a `go` or `defer` call; the called function itself
    /// is not visited.
    fn call_args(&mut self, call: Node) {
        match call.kind() {
            "call_expression" => {
                if let Some(args) = call.child_by_field_name("arguments") {
                    let mut cursor = args.walk();
                    for arg in args.named_children(&mut cursor) {
                        self.expr(Some(arg));
                    }
                }
            }
            "type_conversion_expression" => {
                self.expr(call.child_by_field_name("operand"))
            }
            _ => {}
        }
    }

    fn expr(&mut self, expr: Option<Node>) {
        let Some(expr) = expr else { return };
        match expr.kind() {
            "func_literal" => {
                if let Some(body) = expr.child_by_field_name("body") {
                    self.block(body);
                }
                return;
            }
            "binary_expression" => {
                let op =
                    expr.child_by_field_name("operator").map(|o| o.kind());
                if matches!(op, Some("&&" | "||")) {
                    self.score += 1;
                }
            }
            _ => {}
        }
        let mut cursor = expr.walk();
        for child in expr.named_children(&mut cursor) {
            self.expr(Some(child));
        }
    }
}
