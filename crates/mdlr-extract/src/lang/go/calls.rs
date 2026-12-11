//! The calls a Go function body makes, as unit ids where the syntax and the
//! project's declarations identify the callee.
//!
//! - `f()`: a function of the same package (or a dot-imported one) becomes
//!   `file::f`; anything else (a builtin, a conversion, a local function
//!   value) stays the bare name.
//! - `pkg.F()`: through the file's imports to the project package's
//!   function, `file::F`; a type or variable of that package stays the bare
//!   name `F`; calls into packages outside the project are dropped.
//! - `x.M()`: when the type of `x` is known, its method (or a promoted
//!   method of an embedded field) becomes `file::T::M`; a function-typed
//!   field stays the bare name `M`; methods of interfaces and of types
//!   outside the project are dropped.
//!
//! Types of values come from receivers, parameters, `var` declarations,
//! `:=` from composite literals, conversions and calls with declared result
//! types, `range` over slices and maps, field accesses and type switches.
//! Scoping is flat per function: a later declaration of a name replaces an
//! earlier one.
//!
//! Closures are folded into the enclosing function. A `go` or `defer`
//! statement records its call and visits only the call's arguments.

use super::project::{Imports, Member, Project, Ty, raw_type};
use crate::syntax::text;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// What a function body resolves names against.
pub(super) struct FileContext<'a> {
    pub project: &'a Project,
    /// The package directory, relative to the root.
    pub dir: &'a str,
    pub imports: &'a Imports,
    pub src: &'a str,
}

/// The calls made by the function declared by `func` (a function or method
/// declaration), in first-occurrence order without duplicates.
pub(super) fn calls(ctx: &FileContext, func: Node, body: Node) -> Vec<String> {
    let mut walker = Walker {
        ctx,
        scope: HashMap::new(),
        calls: Vec::new(),
        seen: HashSet::new(),
    };
    for field in ["receiver", "parameters", "result"] {
        if let Some(params) = func.child_by_field_name(field) {
            walker.bind_params(params);
        }
    }
    walker.visit(body);
    walker.calls
}

struct Walker<'a, 'c> {
    ctx: &'c FileContext<'a>,
    /// Local names, with their type when known.
    scope: HashMap<String, Option<Ty>>,
    calls: Vec<String>,
    seen: HashSet<String>,
}

impl Walker<'_, '_> {
    fn text(&self, node: Node) -> &str {
        text(node, self.ctx.src)
    }

    fn record(&mut self, call: Option<String>) {
        if let Some(call) = call
            && self.seen.insert(call.clone())
        {
            self.calls.push(call);
        }
    }

    /// When `operand` is an import name (an identifier no local shadows):
    /// `Some(dir)` for a project package, `Some(None)` for another import.
    fn imported(&self, operand: Node) -> Option<Option<&str>> {
        let name = self.text(operand);
        if operand.kind() != "identifier" || self.scope.contains_key(name) {
            return None;
        }
        self.ctx.imports.get(name)
    }

    fn visit(&mut self, node: Node) {
        match node.kind() {
            "call_expression" | "type_conversion_expression" => {
                let call = self.callee(node);
                self.record(call);
                self.visit_children(node);
            }
            "go_statement" | "defer_statement" => {
                let Some(call) = node.named_child(0) else { return };
                match call.kind() {
                    "call_expression" => {
                        let callee = self.callee(call);
                        self.record(callee);
                        if let Some(args) =
                            call.child_by_field_name("arguments")
                        {
                            self.visit_children(args);
                        }
                    }
                    "type_conversion_expression" => {
                        let callee = self.callee(call);
                        self.record(callee);
                        if let Some(operand) =
                            call.child_by_field_name("operand")
                        {
                            self.visit(operand);
                        }
                    }
                    _ => self.visit(call),
                }
            }
            "func_literal" => {
                if let Some(params) = node.child_by_field_name("parameters") {
                    self.bind_params(params);
                }
                if let Some(body) = node.child_by_field_name("body") {
                    self.visit(body);
                }
            }
            "short_var_declaration" => {
                self.visit_field(node, "right");
                self.bind(
                    node.child_by_field_name("left"),
                    node.child_by_field_name("right"),
                );
            }
            "var_spec" => {
                self.visit_field(node, "value");
                let declared = node
                    .child_by_field_name("type")
                    .map(|t| self.resolve_type(t));
                match declared {
                    Some(ty) => {
                        for name in node
                            .children_by_field_name("name", &mut node.walk())
                        {
                            let name = self.text(name).to_string();
                            self.scope.insert(name, ty.clone());
                        }
                    }
                    None => {
                        let names: Vec<Node> = node
                            .children_by_field_name("name", &mut node.walk())
                            .collect();
                        self.bind_names(
                            &names,
                            node.child_by_field_name("value"),
                        );
                    }
                }
            }
            "range_clause" => {
                self.visit_field(node, "right");
                if has_token(node, ":=") {
                    self.bind_range(node);
                }
            }
            "receive_statement" => {
                self.visit_field(node, "right");
                if has_token(node, ":=")
                    && let Some(left) = node.child_by_field_name("left")
                {
                    for name in left.named_children(&mut left.walk()) {
                        let name = self.text(name).to_string();
                        self.scope.insert(name, None);
                    }
                }
            }
            "type_switch_statement" => self.type_switch(node),
            _ => self.visit_children(node),
        }
    }

    fn visit_children(&mut self, node: Node) {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.visit(child);
        }
    }

    fn visit_field(&mut self, node: Node, field: &str) {
        if let Some(child) = node.child_by_field_name(field) {
            self.visit(child);
        }
    }

    /// `switch v := x.(type)`: in a clause listing one type, `v` has that
    /// type.
    fn type_switch(&mut self, node: Node) {
        self.visit_field(node, "initializer");
        self.visit_field(node, "value");
        let alias = node
            .child_by_field_name("alias")
            .and_then(|a| a.named_child(0))
            .map(|a| self.text(a).to_string());
        let mut cursor = node.walk();
        for clause in node.named_children(&mut cursor) {
            if !matches!(clause.kind(), "type_case" | "default_case") {
                continue;
            }
            if let Some(alias) = &alias {
                let types: Vec<Node> = clause
                    .children_by_field_name("type", &mut clause.walk())
                    .collect();
                let ty = match types.as_slice() {
                    [ty] => self.resolve_type(*ty),
                    _ => None,
                };
                self.scope.insert(alias.clone(), ty);
            }
            let mut inner = clause.walk();
            for child in clause.named_children(&mut inner) {
                if child.kind() == "statement_list" {
                    self.visit(child);
                }
            }
        }
    }

    fn bind_params(&mut self, params: Node) {
        if params.kind() != "parameter_list" {
            return;
        }
        let mut cursor = params.walk();
        for param in params.named_children(&mut cursor) {
            let ty = param
                .child_by_field_name("type")
                .and_then(|t| self.resolve_type(t));
            let ty = match param.kind() {
                "parameter_declaration" => ty,
                "variadic_parameter_declaration" => {
                    ty.map(|t| Ty::Elem(Box::new(t)))
                }
                _ => continue,
            };
            for name in param.children_by_field_name("name", &mut param.walk())
            {
                let name = self.text(name).to_string();
                self.scope.insert(name, ty.clone());
            }
        }
    }

    /// Bind the names of `a, b := x, y` or `a, b := f()`.
    fn bind(&mut self, left: Option<Node>, right: Option<Node>) {
        let Some(left) = left else { return };
        let names: Vec<Node> = left.named_children(&mut left.walk()).collect();
        self.bind_names(&names, right);
    }

    fn bind_names(&mut self, names: &[Node], values: Option<Node>) {
        let values: Vec<Node> = values
            .map(|v| v.named_children(&mut v.walk()).collect())
            .unwrap_or_default();
        let types: Vec<Option<Ty>> = if values.len() == 1 && names.len() > 1 {
            let mut types = self.results(values[0]);
            if types.is_empty() {
                types.push(self.type_of(values[0]));
            }
            types
        } else {
            values.iter().map(|v| self.type_of(*v)).collect()
        };
        for (i, name) in names.iter().enumerate() {
            if name.kind() != "identifier" {
                continue;
            }
            let name = self.text(*name).to_string();
            if name != "_" {
                self.scope.insert(name, types.get(i).cloned().flatten());
            }
        }
    }

    /// `for k, v := range x`: `v` gets the element type of `x`.
    fn bind_range(&mut self, clause: Node) {
        let Some(left) = clause.child_by_field_name("left") else { return };
        let elem = match clause
            .child_by_field_name("right")
            .and_then(|r| self.type_of(r))
        {
            Some(Ty::Elem(elem)) => Some(*elem),
            _ => None,
        };
        let names: Vec<Node> = left.named_children(&mut left.walk()).collect();
        for (i, name) in names.iter().enumerate() {
            let name = self.text(*name).to_string();
            let ty = if i == 1 { elem.clone() } else { None };
            self.scope.insert(name, ty);
        }
    }

    fn resolve_type(&self, node: Node) -> Option<Ty> {
        let raw = raw_type(node, self.ctx.src)?;
        self.ctx.project.resolve(&raw, self.ctx.dir, self.ctx.imports)
    }

    fn own_package(&self) -> Option<&super::project::Package> {
        self.ctx.project.package(self.ctx.dir)
    }

    /// The call string for a call or conversion expression.
    fn callee(&self, call: Node) -> Option<String> {
        if call.kind() == "type_conversion_expression" {
            // `f[T](x)` and `h[i](x)` parse as conversions to a generic type.
            let ty = call.child_by_field_name("type")?;
            if ty.kind() != "generic_type"
                || ty
                    .child_by_field_name("type_arguments")?
                    .named_child_count()
                    != 1
            {
                return None;
            }
            let base = ty.child_by_field_name("type")?;
            return match base.kind() {
                "type_identifier" => Some(self.ident_call(self.text(base))),
                "qualified_type" => self.package_call(
                    self.text(base.child_by_field_name("package")?),
                    self.text(base.child_by_field_name("name")?),
                ),
                _ => None,
            };
        }
        if call
            .child_by_field_name("type_arguments")
            .is_some_and(|a| a.named_child_count() != 1)
        {
            return None;
        }
        let mut function = call.child_by_field_name("function")?;
        if function.kind() == "index_expression" {
            function = function.child_by_field_name("operand")?;
        }
        match function.kind() {
            "identifier" => Some(self.ident_call(self.text(function))),
            "selector_expression" => self.selector_call(function),
            _ => None,
        }
    }

    fn ident_call(&self, name: &str) -> String {
        if !self.scope.contains_key(name) {
            if let Some(f) = self.own_package().and_then(|p| p.funcs.get(name))
            {
                return format!("{}::{name}", f.file);
            }
            for dir in &self.ctx.imports.dot {
                if let Some(f) = self
                    .ctx
                    .project
                    .package(dir)
                    .and_then(|p| p.funcs.get(name))
                {
                    return format!("{}::{name}", f.file);
                }
            }
        }
        name.to_string()
    }

    /// `pkg.name(...)` with `pkg` an import name.
    fn package_call(&self, pkg: &str, name: &str) -> Option<String> {
        let dir = self.ctx.imports.get(pkg)??;
        let package = self.ctx.project.package(dir)?;
        if let Some(f) = package.funcs.get(name) {
            return Some(format!("{}::{name}", f.file));
        }
        (package.types.contains_key(name) || package.vars.contains_key(name))
            .then(|| name.to_string())
    }

    fn selector_call(&self, selector: Node) -> Option<String> {
        let operand = selector.child_by_field_name("operand")?;
        let name = self.text(selector.child_by_field_name("field")?);
        if operand.kind() == "identifier" {
            let x = self.text(operand);
            if let Some(ty) = self.scope.get(x) {
                return self.member_call(ty.as_ref(), name);
            }
            if self.ctx.imports.get(x).is_some() {
                return self.package_call(x, name);
            }
            let package = self.own_package()?;
            if package.vars.contains_key(x) {
                let ty = self.ctx.project.var_type(self.ctx.dir, x);
                return self.member_call(ty.as_ref(), name);
            }
            if package.types.contains_key(x) || package.methods.contains_key(x)
            {
                // A method expression, `T.M(recv, ...)`.
                let ty = Ty::Named {
                    dir: self.ctx.dir.to_string(),
                    name: x.to_string(),
                };
                return self.member_call(Some(&ty), name);
            }
            return None;
        }
        let ty = self.type_of(operand);
        self.member_call(ty.as_ref(), name)
    }

    fn member_call(&self, ty: Option<&Ty>, name: &str) -> Option<String> {
        let Some(Ty::Named { dir, name: type_name }) = ty else { return None };
        match self.ctx.project.member(dir, type_name, name)? {
            Member::Method { type_name, func } => {
                Some(format!("{}::{type_name}::{name}", func.file))
            }
            Member::Field(_) => Some(name.to_string()),
            Member::InterfaceMethod(_) => None,
        }
    }

    /// The result types of a call, when its callee is known.
    fn results(&self, call: Node) -> Vec<Option<Ty>> {
        match call.kind() {
            "call_expression" => {}
            "type_assertion_expression" | "index_expression" => {
                return vec![self.type_of(call)];
            }
            _ => return Vec::new(),
        }
        let Some(mut function) = call.child_by_field_name("function") else {
            return Vec::new();
        };
        if function.kind() == "index_expression" {
            let Some(operand) = function.child_by_field_name("operand") else {
                return Vec::new();
            };
            function = operand;
        }
        match function.kind() {
            "identifier" => {
                let name = self.text(function);
                if let Some(ty) = self.scope.get(name) {
                    return vec![
                        ty.as_ref()
                            .and_then(|t| self.ctx.project.call_result(t)),
                    ];
                }
                let package = self.own_package();
                if let Some(f) = package.and_then(|p| p.funcs.get(name)) {
                    return f.results.clone();
                }
                if name == "new" || name == "make" {
                    let arg = call
                        .child_by_field_name("arguments")
                        .and_then(|a| a.named_child(0));
                    return vec![arg.and_then(|a| self.resolve_type(a))];
                }
                if package.is_some_and(|p| p.types.contains_key(name)) {
                    return vec![Some(Ty::Named {
                        dir: self.ctx.dir.to_string(),
                        name: name.to_string(),
                    })];
                }
                for dir in &self.ctx.imports.dot {
                    if let Some(f) = self
                        .ctx
                        .project
                        .package(dir)
                        .and_then(|p| p.funcs.get(name))
                    {
                        return f.results.clone();
                    }
                }
                Vec::new()
            }
            "selector_expression" => {
                let (Some(operand), Some(field)) = (
                    function.child_by_field_name("operand"),
                    function.child_by_field_name("field"),
                ) else {
                    return Vec::new();
                };
                let name = self.text(field);
                if let Some(dir) = self.imported(operand) {
                    let Some((dir, package)) = dir
                        .and_then(|d| Some((d, self.ctx.project.package(d)?)))
                    else {
                        return Vec::new();
                    };
                    if let Some(f) = package.funcs.get(name) {
                        return f.results.clone();
                    }
                    if package.types.contains_key(name) {
                        return vec![Some(Ty::Named {
                            dir: dir.to_string(),
                            name: name.to_string(),
                        })];
                    }
                    return Vec::new();
                }
                match self.type_of(operand) {
                    Some(Ty::Named { dir, name: type_name }) => {
                        match self.ctx.project.member(&dir, &type_name, name) {
                            Some(Member::Method { func, .. }) => {
                                func.results.clone()
                            }
                            Some(Member::InterfaceMethod(results)) => {
                                results.to_vec()
                            }
                            Some(Member::Field(ty)) => {
                                vec![ty.and_then(|t| {
                                    self.ctx.project.call_result(&t)
                                })]
                            }
                            None => Vec::new(),
                        }
                    }
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    /// The type of an expression, when it can be told from the syntax and
    /// the project's declarations.
    fn type_of(&self, expr: Node) -> Option<Ty> {
        match expr.kind() {
            "identifier" => {
                let name = self.text(expr);
                match self.scope.get(name) {
                    Some(ty) => ty.clone(),
                    None => self.ctx.project.var_type(self.ctx.dir, name),
                }
            }
            "parenthesized_expression" => self.type_of(expr.named_child(0)?),
            "unary_expression" => {
                let op = expr.child_by_field_name("operator")?.kind();
                match op {
                    "&" | "*" => {
                        self.type_of(expr.child_by_field_name("operand")?)
                    }
                    _ => None,
                }
            }
            "composite_literal" => {
                self.resolve_type(expr.child_by_field_name("type")?)
            }
            "type_assertion_expression" => {
                self.resolve_type(expr.child_by_field_name("type")?)
            }
            "type_conversion_expression" => {
                let ty = expr.child_by_field_name("type")?;
                if ty.kind() == "generic_type" {
                    let base = ty.child_by_field_name("type")?;
                    let name = self.text(base);
                    if let Some(f) =
                        self.own_package().and_then(|p| p.funcs.get(name))
                    {
                        return f.results.first().cloned().flatten();
                    }
                }
                self.resolve_type(ty)
            }
            "call_expression" => {
                self.results(expr).into_iter().next().flatten()
            }
            "selector_expression" => {
                let operand = expr.child_by_field_name("operand")?;
                let name = self.text(expr.child_by_field_name("field")?);
                if let Some(dir) = self.imported(operand) {
                    return self.ctx.project.var_type(dir?, name);
                }
                let Ty::Named { dir, name: type_name } =
                    self.type_of(operand)?
                else {
                    return None;
                };
                match self.ctx.project.member(&dir, &type_name, name)? {
                    Member::Field(ty) => ty,
                    Member::Method { .. } | Member::InterfaceMethod(_) => None,
                }
            }
            "index_expression" => {
                match self.type_of(expr.child_by_field_name("operand")?)? {
                    Ty::Elem(elem) => Some(*elem),
                    Ty::Named { .. } | Ty::Func(_) => None,
                }
            }
            "slice_expression" => {
                self.type_of(expr.child_by_field_name("operand")?)
            }
            _ => None,
        }
    }
}

fn has_token(node: Node, token: &str) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor).any(|c| !c.is_named() && c.kind() == token)
}
