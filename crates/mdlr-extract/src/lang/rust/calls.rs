//! Call targets of a function body, as unit ids where the syntax resolves
//! them.
//!
//! Paths (`f()`, `m::f()`, `Type::f()`, `Self::f()`, `Trait::f()`,
//! `crate::`/`self::`/`super::` paths) are resolved through the module's
//! items and imports. A function named outside callee position
//! (`.map(helper)`) counts as a call, since it is called wherever the value
//! ends up. A method call resolves when the receiver's type is known: `self`,
//! a typed parameter or `let`, a pattern binding of a known variant, a struct
//! field, or the result of a call whose return type is written down. A
//! receiver whose type is a type parameter or `impl`/`dyn Trait` calls the
//! trait's method. Methods of impls of traits from outside the project
//! (`Display::fmt`, `Iterator::next`, ...) are not resolved. Items nested in
//! the body count as part of it.
//!
//! Calls of the project's `macro_rules!` macros are expanded and searched.
//! The arguments of other macros (`format!`, `assert!`, ...) are token trees;
//! they are parsed as expressions and searched for functions only.
//!
//! Code disabled by `#[cfg]` inside a body is searched for paths that
//! resolve in the module's scope (functions, tuple structs, variants) but
//! not for methods, which need the types of disabled code.

use super::cfg;
use super::macros;
use super::project::{
    Ns, Project, Res, Ty, TyRef, find_kind, ty_ref, type_params,
};
use super::syntax_util::{Import, path_segments, type_path, use_imports};
use crate::syntax::text;
use std::collections::HashMap;
use tree_sitter::Node;

/// Nested macro calls deeper than this are not searched.
const MAX_MACRO_DEPTH: usize = 8;

/// Where a function body sits: its module and, inside an impl block, the
/// impl's self type.
pub(super) struct Scope<'a> {
    pub project: &'a Project,
    pub module: usize,
    /// The prefix `Self::f` resolves under: the impl's struct/enum id, or the
    /// module's id prefix for an impl on any other type.
    pub self_prefix: Option<String>,
    /// The impl's struct/enum id, if it has one.
    pub self_adt: Option<String>,
    /// Type parameters of the function and its impl → their trait bounds.
    pub generics: HashMap<String, Vec<String>>,
}

pub(super) fn calls(
    func: Node,
    body: Node,
    src: &str,
    scope: &Scope,
) -> Vec<String> {
    let mut imports = Vec::new();
    collect_body_imports(body, src, &mut imports);
    let mut walker =
        Walker { scope, bindings: Vec::new(), imports, calls: Vec::new() };
    walker.collect_bindings(func, src);
    walker.walk(body, src, Ctx { macro_depth: 0, mode: Mode::Normal });
    walker.calls
}

/// The type parameters declared by `items` (an impl block and a function)
/// with the traits that bound them, in `<T: Trait>` and `where` clauses.
pub(super) fn generics(
    project: &Project,
    m: usize,
    items: &[Node],
    src: &str,
) -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    let mut add_bounds = |name: String, bounds: Option<Node>| {
        let entry = out.entry(name).or_default();
        let Some(bounds) = bounds else { return };
        let mut cursor = bounds.walk();
        for bound in bounds.named_children(&mut cursor) {
            let Some(path) = type_path(bound, src) else { continue };
            if let Some(Res::Trait(id)) = project.resolve(m, &path, Ns::Type) {
                entry.push(id);
            }
        }
    };
    for item in items {
        for name in type_params(*item, src) {
            add_bounds(name, None);
        }
        if let Some(params) = item.child_by_field_name("type_parameters") {
            let mut cursor = params.walk();
            for p in params.named_children(&mut cursor) {
                if p.kind() != "type_parameter" {
                    continue;
                }
                if let Some(name) = p.child_by_field_name("name") {
                    add_bounds(
                        text(name, src).to_string(),
                        p.child_by_field_name("bounds"),
                    );
                }
            }
        }
        let mut cursor = item.walk();
        let clauses: Vec<Node> = item
            .children(&mut cursor)
            .filter(|c| c.kind() == "where_clause")
            .collect();
        for clause in clauses {
            let mut cursor = clause.walk();
            for pred in clause.named_children(&mut cursor) {
                let Some(left) = pred.child_by_field_name("left") else {
                    continue;
                };
                if left.kind() == "type_identifier" {
                    add_bounds(
                        text(left, src).to_string(),
                        pred.child_by_field_name("bounds"),
                    );
                }
            }
        }
    }
    out
}

/// How a node's calls are found.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Normal,
    /// Inside the arguments of a macro that is not expanded: functions only.
    Opaque,
    /// Inside code disabled by `#[cfg]`: module-scope paths only.
    Inactive,
}

#[derive(Clone, Copy)]
struct Ctx {
    /// > 0 inside macro expansions and re-parsed macro arguments, whose byte
    /// > offsets don't match the function's.
    macro_depth: usize,
    mode: Mode,
}

/// A local variable: its name, the byte offset from which it is in scope,
/// and its type if known.
struct Binding {
    name: String,
    from: usize,
    ty: Option<Ty>,
}

struct Walker<'a> {
    scope: &'a Scope<'a>,
    /// The function's local bindings in source order.
    bindings: Vec<Binding>,
    /// `use` declarations inside the body.
    imports: Vec<Import>,
    calls: Vec<String>,
}

impl Walker<'_> {
    fn push(&mut self, id: String) {
        if !self.calls.contains(&id) {
            self.calls.push(id);
        }
    }

    /// Visit every node under `root`.
    fn walk(&mut self, root: Node, src: &str, ctx: Ctx) {
        let mut stack = vec![(root, ctx, Place { parent: "", field: None })];
        while let Some((node, ctx, place)) = stack.pop() {
            match node.kind() {
                "call_expression" => self.call(node, src, ctx),
                "identifier" | "scoped_identifier" => {
                    if place.is_value() {
                        self.value(node, src, ctx);
                    }
                    continue;
                }
                "generic_function" => {
                    let is_callee = place.parent == "call_expression"
                        && place.field == Some("function");
                    if !is_callee && place.is_value() {
                        self.value(node, src, ctx);
                    }
                }
                "macro_invocation" => {
                    self.macro_call(node, src, ctx);
                    continue;
                }
                "token_tree" | "line_comment" | "block_comment" => continue,
                _ => {}
            }
            let mut children = Vec::new();
            let mut cursor = node.walk();
            if cursor.goto_first_child() {
                loop {
                    let child = cursor.node();
                    if child.is_named() {
                        children.push((child, cursor.field_name()));
                    }
                    if !cursor.goto_next_sibling() {
                        break;
                    }
                }
            }
            let nodes: Vec<Node> = children.iter().map(|(c, _)| *c).collect();
            let flags = cfg::active_flags(&nodes, src);
            for ((child, field), active) in
                children.into_iter().zip(flags).rev()
            {
                let mut child_ctx = ctx;
                if !active {
                    child_ctx.mode = Mode::Inactive;
                }
                stack.push((
                    child,
                    child_ctx,
                    Place { parent: node.kind(), field },
                ));
            }
        }
    }

    fn call(&mut self, call: Node, src: &str, ctx: Ctx) {
        let Some(callee) = callee(call) else {
            return;
        };
        if callee.kind() == "field_expression" {
            if ctx.mode != Mode::Normal {
                return;
            }
            if let Some(id) = self.method_target(callee, src, ctx) {
                self.push(id);
            }
            return;
        }
        let Some(segs) = path_segments(callee, src) else {
            return;
        };
        match (self.resolve(&segs, Ns::Value, callee, ctx), ctx.mode) {
            (Some(Res::Fn(id)), _) => self.push(id),
            (Some(Res::Method(id)), Mode::Normal) => self.push(id),
            (Some(Res::TupleStruct(id)), Mode::Normal | Mode::Inactive) => {
                self.push(id)
            }
            (
                Some(Res::Variant { enum_id, name }),
                Mode::Normal | Mode::Inactive,
            ) => {
                self.push(Res::variant_id(&enum_id, &name));
            }
            _ => {}
        }
    }

    /// A path in value position: only a function counts.
    fn value(&mut self, node: Node, src: &str, ctx: Ctx) {
        let Some(segs) = path_segments(node, src) else {
            return;
        };
        match (self.resolve(&segs, Ns::Value, node, ctx), ctx.mode) {
            (Some(Res::Fn(id)), _) => self.push(id),
            (Some(Res::Method(id)), Mode::Normal) => self.push(id),
            _ => {}
        }
    }

    /// The method a `receiver.name` callee calls, when the receiver's type is
    /// known and has that method.
    fn method_target(
        &self,
        field_expr: Node,
        src: &str,
        ctx: Ctx,
    ) -> Option<String> {
        let receiver = field_expr.child_by_field_name("value")?;
        let name = text(field_expr.child_by_field_name("field")?, src);
        let ty = self.type_of(receiver, src, ctx)?;
        self.scope.project.method_id(&ty, name)
    }

    /// Resolve a written type, type parameters included.
    fn resolve_ty(&self, ty: &TyRef) -> Option<Ty> {
        match ty {
            TyRef::Path(segs) if segs.len() == 1 => {
                match self.scope.generics.get(&segs[0]) {
                    Some(bounds) => Some(Ty::Traits(bounds.clone())),
                    None => self.resolve_written(ty),
                }
            }
            TyRef::Wrap(inner) => {
                Some(Ty::Wrap(Box::new(self.resolve_ty(inner)?)))
            }
            _ => self.resolve_written(ty),
        }
    }

    fn resolve_written(&self, ty: &TyRef) -> Option<Ty> {
        self.scope.project.resolve_ty(
            self.scope.module,
            ty,
            self.scope.self_adt.as_deref(),
        )
    }

    /// The type of an expression, as far as signatures and field types tell.
    fn type_of(&self, expr: Node, src: &str, ctx: Ctx) -> Option<Ty> {
        let project = self.scope.project;
        match expr.kind() {
            "self" => self.scope.self_adt.clone().map(Ty::Adt),
            "identifier" => {
                self.binding(text(expr, src), expr, ctx)?.ty.clone()
            }
            "field_expression" => {
                let base = self.type_of(
                    expr.child_by_field_name("value")?,
                    src,
                    ctx,
                )?;
                let field = text(expr.child_by_field_name("field")?, src);
                let Ty::Adt(adt) = base else { return None };
                project.field_type(&adt, field).or_else(|| {
                    match project.field_ty_ref(&adt, field)? {
                        TyRef::Path(segs) if segs.len() == 1 => self
                            .scope
                            .generics
                            .get(&segs[0])
                            .map(|b| Ty::Traits(b.clone())),
                        _ => None,
                    }
                })
            }
            "call_expression" => {
                let callee = callee(expr)?;
                if callee.kind() == "field_expression" {
                    let receiver = callee.child_by_field_name("value")?;
                    let name = text(callee.child_by_field_name("field")?, src);
                    let recv_ty = self.type_of(receiver, src, ctx)?;
                    return match recv_ty {
                        Ty::Adt(adt) if project.has_method(&adt, name) => {
                            project.method_return(&adt, name)
                        }
                        Ty::Wrap(inner) if is_unwrap_method(name) => {
                            Some(*inner)
                        }
                        Ty::Prim(key)
                            if key == "*"
                                && is_pointer_offset_method(name) =>
                        {
                            Some(Ty::Prim(key))
                        }
                        ty if is_identity_method(name) => Some(ty),
                        _ => None,
                    };
                }
                let segs = path_segments(callee, src)?;
                match self.resolve(&segs, Ns::Value, callee, ctx)? {
                    Res::Fn(id) => project.fn_return(&id),
                    Res::TupleStruct(id) => Some(Ty::Adt(id)),
                    Res::Variant { enum_id, .. } => Some(Ty::Adt(enum_id)),
                    Res::Method(id) => {
                        let (adt, name) = id.rsplit_once("::")?;
                        project.method_return(adt, name)
                    }
                    _ => None,
                }
            }
            "struct_expression" => {
                let name = expr.child_by_field_name("name")?;
                let segs = path_segments(name, src)?;
                match self.resolve(&segs, Ns::Type, name, ctx)? {
                    Res::Adt(id) | Res::TupleStruct(id) => Some(Ty::Adt(id)),
                    Res::Variant { enum_id, .. } => Some(Ty::Adt(enum_id)),
                    _ => None,
                }
            }
            "scoped_identifier" => {
                let segs = path_segments(expr, src)?;
                match self.resolve(&segs, Ns::Value, expr, ctx)? {
                    Res::Variant { enum_id, .. } => Some(Ty::Adt(enum_id)),
                    _ => None,
                }
            }
            "try_expression" => {
                match self.type_of(expr.named_child(0)?, src, ctx)? {
                    Ty::Wrap(inner) => Some(*inner),
                    ty => Some(ty),
                }
            }
            "reference_expression" => {
                self.type_of(expr.child_by_field_name("value")?, src, ctx)
            }
            "parenthesized_expression" | "unary_expression" => {
                self.type_of(expr.named_child(0)?, src, ctx)
            }
            "type_cast_expression" => {
                let ty = ty_ref(expr.child_by_field_name("type")?, src)?;
                self.resolve_ty(&ty)
            }
            _ => None,
        }
    }

    /// The local binding `name` refers to at `at`, if any.
    fn binding(&self, name: &str, at: Node, ctx: Ctx) -> Option<&Binding> {
        let pos =
            if ctx.macro_depth == 0 { at.start_byte() } else { usize::MAX };
        self.bindings.iter().rev().find(|b| b.name == name && b.from <= pos)
    }

    fn resolve(
        &self,
        segs: &[String],
        ns: Ns,
        at: Node,
        ctx: Ctx,
    ) -> Option<Res> {
        let project = self.scope.project;
        let first = segs.first()?;
        if first == "Self" {
            return match (segs, &self.scope.self_adt) {
                ([_], Some(adt)) if ns == Ns::Value => {
                    Some(Res::TupleStruct(adt.clone()))
                }
                ([_], Some(adt)) => Some(Res::Adt(adt.clone())),
                ([_, name], Some(adt)) => Some(project.assoc(adt, name)),
                ([_, name], None) => Some(Res::Method(format!(
                    "{}::{name}",
                    self.scope.self_prefix.as_ref()?
                ))),
                _ => None,
            };
        }
        if let (Some(bounds), [_, name]) =
            (self.scope.generics.get(first), segs)
        {
            return project
                .method_id(&Ty::Traits(bounds.clone()), name)
                .map(Res::Method);
        }
        if segs.len() == 1
            && ns == Ns::Value
            && self.binding(first, at, ctx).is_some()
        {
            return None;
        }
        for import in &self.imports {
            if import.name.as_deref() == Some(first.as_str()) {
                if let Some(res) =
                    project.resolve(self.scope.module, &import.path, Ns::Type)
                    && let Some(res) =
                        project.resolve_rest(res, &segs[1..], ns)
                {
                    return Some(res);
                }
                let mut path = import.path.clone();
                path.extend_from_slice(&segs[1..]);
                if let Some(res) =
                    project.resolve(self.scope.module, &path, ns)
                {
                    return Some(res);
                }
            }
        }
        if let Some(res) = project.resolve(self.scope.module, segs, ns) {
            return Some(res);
        }
        for import in &self.imports {
            if import.name.is_none() {
                let mut path = import.path.clone();
                path.extend_from_slice(segs);
                if let Some(res) =
                    project.resolve(self.scope.module, &path, ns)
                {
                    return Some(res);
                }
            }
        }
        None
    }

    /// Record the function's local bindings in source order, typing those
    /// whose type is written down or follows from their initializer.
    fn collect_bindings(&mut self, func: Node, src: &str) {
        let mut sites = Vec::new();
        let mut stack = vec![func];
        while let Some(n) = stack.pop() {
            match n.kind() {
                "parameter" | "let_declaration" | "for_expression"
                | "let_condition" | "closure_parameters" | "match_arm" => {
                    sites.push(n)
                }
                "token_tree" => continue,
                _ => {}
            }
            let mut cursor = n.walk();
            let children: Vec<Node> = n.named_children(&mut cursor).collect();
            stack.extend(children.into_iter().rev());
        }
        let ctx = Ctx { macro_depth: 0, mode: Mode::Normal };
        for site in sites {
            let pattern = match site.kind() {
                "closure_parameters" => Some(site),
                "match_arm" => site
                    .child_by_field_name("pattern")
                    .and_then(|p| p.named_child(0)),
                _ => site.child_by_field_name("pattern"),
            };
            let Some(pattern) = pattern else { continue };
            let from = match site.kind() {
                "parameter" => 0,
                "let_declaration" => site.end_byte(),
                "let_condition" | "for_expression" => site
                    .child_by_field_name("value")
                    .map_or(site.end_byte(), |v| v.end_byte()),
                "match_arm" => pattern.end_byte(),
                _ => site.start_byte(),
            };
            let ty = match site.kind() {
                "parameter" | "let_declaration" => {
                    let annotated = site
                        .child_by_field_name("type")
                        .and_then(|t| self.resolve_ty(&ty_ref(t, src)?));
                    annotated.or_else(|| {
                        self.type_of(
                            site.child_by_field_name("value")?,
                            src,
                            ctx,
                        )
                    })
                }
                "let_condition" => site
                    .child_by_field_name("value")
                    .and_then(|v| self.type_of(v, src, ctx)),
                "match_arm" => {
                    let scrutinee =
                        site.parent().and_then(|list| list.parent());
                    scrutinee.and_then(|m| {
                        self.type_of(m.child_by_field_name("value")?, src, ctx)
                    })
                }
                _ => None,
            };
            self.bind_pattern(pattern, ty, from, src);
        }
    }

    /// Bind the names of `pattern`, matched against a value of type `ty`.
    fn bind_pattern(
        &mut self,
        pattern: Node,
        ty: Option<Ty>,
        from: usize,
        src: &str,
    ) {
        let project = self.scope.project;
        let ctx = Ctx { macro_depth: 0, mode: Mode::Normal };
        match pattern.kind() {
            "identifier" => {
                self.bindings.push(Binding {
                    name: text(pattern, src).to_string(),
                    from,
                    ty,
                });
            }
            "tuple_struct_pattern" => {
                let path = pattern.child_by_field_name("type");
                let segs = path
                    .and_then(|p| path_segments(p, src))
                    .unwrap_or_default();
                let res =
                    path.and_then(|p| self.resolve(&segs, Ns::Value, p, ctx));
                let mut cursor = pattern.walk();
                let parts: Vec<Node> = pattern
                    .named_children(&mut cursor)
                    .filter(|c| Some(*c) != path)
                    .collect();
                for (i, part) in parts.into_iter().enumerate() {
                    let index = i.to_string();
                    let part_ty = match (&res, &ty) {
                        (Some(Res::Variant { enum_id, name }), _) => {
                            project.variant_field(enum_id, name, &index)
                        }
                        (Some(Res::TupleStruct(id)), _) => {
                            project.field_type(id, &index)
                        }
                        (_, Some(Ty::Wrap(inner)))
                            if i == 0
                                && matches!(segs.as_slice(), [s] if s == "Some" || s == "Ok") =>
                        {
                            Some((**inner).clone())
                        }
                        _ => None,
                    };
                    self.bind_pattern(part, part_ty, from, src);
                }
            }
            "struct_pattern" => {
                let path = pattern.child_by_field_name("type");
                let segs = path
                    .and_then(|p| path_segments(p, src))
                    .unwrap_or_default();
                let res =
                    path.and_then(|p| self.resolve(&segs, Ns::Type, p, ctx));
                let mut cursor = pattern.walk();
                let fields: Vec<Node> = pattern
                    .named_children(&mut cursor)
                    .filter(|c| c.kind() == "field_pattern")
                    .collect();
                for field in fields {
                    let Some(name) = field.child_by_field_name("name") else {
                        continue;
                    };
                    let fname = text(name, src);
                    let field_ty = match &res {
                        Some(Res::Variant { enum_id, name }) => {
                            project.variant_field(enum_id, name, fname)
                        }
                        Some(Res::Adt(id)) => project.field_type(id, fname),
                        _ => None,
                    };
                    match field.child_by_field_name("pattern") {
                        Some(p) => self.bind_pattern(p, field_ty, from, src),
                        None => self.bindings.push(Binding {
                            name: fname.to_string(),
                            from,
                            ty: field_ty,
                        }),
                    }
                }
            }
            "reference_pattern" | "ref_pattern" | "mut_pattern" => {
                if let Some(inner) = pattern
                    .named_children(&mut pattern.walk())
                    .find(|c| c.kind() != "mutable_specifier")
                {
                    self.bind_pattern(inner, ty, from, src);
                }
            }
            "captured_pattern" => {
                let mut cursor = pattern.walk();
                let parts: Vec<Node> =
                    pattern.named_children(&mut cursor).collect();
                for part in parts {
                    self.bind_pattern(part, ty.clone(), from, src);
                }
            }
            "or_pattern" => {
                let mut cursor = pattern.walk();
                let parts: Vec<Node> =
                    pattern.named_children(&mut cursor).collect();
                for part in parts {
                    self.bind_pattern(part, ty.clone(), from, src);
                }
            }
            _ => {
                let mut names = Vec::new();
                pattern_bindings(pattern, src, &mut names);
                for name in names {
                    self.bindings.push(Binding { name, from, ty: None });
                }
            }
        }
    }

    /// Search a macro call: the expansion of a project macro, otherwise the
    /// arguments parsed as expressions (`m!(a, b)` as the call `__m(a, b)`,
    /// `m![x; n]` as an array).
    fn macro_call(&mut self, mac: Node, src: &str, ctx: Ctx) {
        if ctx.macro_depth >= MAX_MACRO_DEPTH {
            return;
        }
        let Some(tree) = find_kind(mac, "token_tree") else {
            return;
        };
        if ctx.mode != Mode::Inactive
            && let Some(expansion) = self.expand(mac, tree, src)
        {
            let wrapped = format!("fn __m() {{ {expansion} }}");
            if let Some(parsed) = super::parse(&wrapped) {
                let body = parsed
                    .root_node()
                    .named_child(0)
                    .and_then(|f| f.child_by_field_name("body"));
                if let Some(body) = body {
                    collect_body_imports(body, &wrapped, &mut self.imports);
                    self.walk(
                        body,
                        &wrapped,
                        Ctx {
                            macro_depth: ctx.macro_depth + 1,
                            mode: ctx.mode,
                        },
                    );
                }
            }
            return;
        }
        let inner = macros::inner_text(tree, src);
        let wrapped = if text(tree, src).starts_with('[') {
            format!("fn __m() {{ [{inner}]; }}")
        } else {
            format!("fn __m() {{ __m({inner}); }}")
        };
        let Some(parsed) = super::parse(&wrapped) else {
            return;
        };
        let body = parsed
            .root_node()
            .named_child(0)
            .and_then(|f| f.child_by_field_name("body"));
        if let Some(body) = body {
            let mode = if ctx.mode == Mode::Inactive {
                Mode::Inactive
            } else {
                Mode::Opaque
            };
            self.walk(
                body,
                &wrapped,
                Ctx { macro_depth: ctx.macro_depth + 1, mode },
            );
        }
    }

    /// The expansion of a call of one of the project's `macro_rules!` macros.
    fn expand(&self, mac: Node, args: Node, src: &str) -> Option<String> {
        let project = self.scope.project;
        let path = text(mac.child_by_field_name("macro")?, src);
        let name = path.rsplit("::").next()?;
        let defs = project.macros.get(name)?;
        let krate = project.modules[self.scope.module].krate;
        let def =
            defs.iter().find(|d| d.krate == krate).or_else(|| defs.first())?;
        let dollar_crate = project.dollar_crate(def.krate, krate);
        def.expand(args, src, &dollar_crate)
    }
}

/// The callee of a call, with turbofish generic arguments looked through.
fn callee(call: Node) -> Option<Node> {
    let callee = call.child_by_field_name("function")?;
    if callee.kind() == "generic_function" {
        return callee.child_by_field_name("function");
    }
    Some(callee)
}

/// Methods that return (a copy of, or a reference to) their receiver.
fn is_identity_method(name: &str) -> bool {
    matches!(
        name,
        "clone" | "to_owned" | "as_ref" | "as_mut" | "borrow" | "borrow_mut"
    )
}

/// Raw pointer methods that return a pointer.
fn is_pointer_offset_method(name: &str) -> bool {
    matches!(
        name,
        "add"
            | "sub"
            | "offset"
            | "byte_add"
            | "byte_sub"
            | "wrapping_add"
            | "wrapping_sub"
            | "cast"
    )
}

/// Methods that take the value out of an `Option` or `Result`.
fn is_unwrap_method(name: &str) -> bool {
    matches!(
        name,
        "unwrap" | "expect" | "unwrap_or_default" | "unwrap_unchecked"
    )
}

/// Where a node sits: its parent's kind and the field it fills there.
#[derive(Clone, Copy)]
struct Place<'a> {
    parent: &'a str,
    field: Option<&'a str>,
}

impl Place<'_> {
    /// Whether a path here is an expression whose value is used (an
    /// argument, operand, initializer, element, returned value, ...), as
    /// opposed to a callee, a pattern, a type or a macro name.
    fn is_value(&self) -> bool {
        match self.parent {
            "arguments"
            | "array_expression"
            | "tuple_expression"
            | "binary_expression"
            | "unary_expression"
            | "reference_expression"
            | "return_expression"
            | "break_expression"
            | "parenthesized_expression"
            | "block"
            | "expression_statement"
            | "index_expression"
            | "range_expression"
            | "await_expression"
            | "try_expression"
            | "yield_expression"
            | "assignment_expression"
            | "compound_assignment_expr"
            | "base_field_initializer" => true,
            "let_declaration"
            | "field_initializer"
            | "match_arm"
            | "type_cast_expression"
            | "let_condition"
            | "match_expression" => self.field == Some("value"),
            "closure_expression" => self.field == Some("body"),
            "if_expression" | "while_expression" => {
                self.field == Some("condition")
            }
            _ => false,
        }
    }
}

/// The names a pattern binds.
fn pattern_bindings(pattern: Node, src: &str, out: &mut Vec<String>) {
    let mut stack = vec![pattern];
    while let Some(n) = stack.pop() {
        match n.kind() {
            "identifier" => out.push(text(n, src).to_string()),
            "scoped_identifier"
            | "type_identifier"
            | "scoped_type_identifier"
            | "generic_type"
            | "closure_expression"
            | "block" => {}
            _ => {
                let mut cursor = n.walk();
                for child in n.named_children(&mut cursor) {
                    let field = |name: &str| {
                        n.child_by_field_name(name) == Some(child)
                    };
                    let skip = matches!(
                        n.kind(),
                        "tuple_struct_pattern"
                            | "struct_pattern"
                            | "parameter"
                    ) && field("type")
                        || n.kind() == "match_pattern" && field("condition");
                    if !skip {
                        stack.push(child);
                    }
                }
            }
        }
    }
}

/// The `use` declarations anywhere in a function body.
fn collect_body_imports(body: Node, src: &str, out: &mut Vec<Import>) {
    let mut stack = vec![body];
    while let Some(n) = stack.pop() {
        if n.kind() == "use_declaration" {
            out.extend(use_imports(n, src));
            continue;
        }
        if n.kind() == "token_tree" {
            continue;
        }
        let mut cursor = n.walk();
        stack.extend(n.named_children(&mut cursor));
    }
}
