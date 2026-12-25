//! The calls a unit makes, as unit ids.
//!
//! A callee is looked up by the type of its receiver, which comes from what
//! the source spells out: `self`, parameter and variable types, `Foo(...)`,
//! `Foo.shared`, the declared types of properties and the declared results of
//! functions. Overloads are told apart by argument labels. A bare name is a
//! function nested in the unit, a member of the enclosing type, a global or a
//! type.
//!
//! When the receiver's type is unknown, the call resolves only if exactly one
//! type in the project has a method of that name taking those labels, and
//! the name says something about the receiver (see
//! [`is_telling_name`]). When its type is known but comes from outside the
//! project, only methods the project adds in extensions are considered. Other
//! calls are not recorded.
//!
//! Reading a computed property, passing a function as a value and
//! `#selector(...)` count as calls.

use super::decls::{Decl, bindings, type_name};
use super::project::{Args, Project};
use super::{child_of_kind, is_nested_unit, named_children};
use crate::syntax::text;
use std::collections::HashMap;
use tree_sitter::Node;

/// The type of a value that comes from outside the project.
const OUTSIDE: &str = "?";

/// Methods of the standard library's collections and optionals, which most
/// values of unknown type are.
const COLLECTION_METHODS: &[&str] = &[
    "append",
    "allSatisfy",
    "compactMap",
    "contains",
    "count",
    "dropFirst",
    "dropLast",
    "enumerated",
    "filter",
    "first",
    "firstIndex",
    "flatMap",
    "forEach",
    "formUnion",
    "index",
    "insert",
    "intersection",
    "joined",
    "last",
    "lastIndex",
    "makeIterator",
    "map",
    "max",
    "min",
    "move",
    "popLast",
    "prefix",
    "reduce",
    "remove",
    "removeAll",
    "removeFirst",
    "removeLast",
    "removeValue",
    "replaceSubrange",
    "reverse",
    "reversed",
    "shuffle",
    "shuffled",
    "sort",
    "sorted",
    "split",
    "subtracting",
    "suffix",
    "swapAt",
    "union",
    "updateValue",
];

/// The distinct units `decl` calls, in source order.
pub(super) fn calls(
    project: &Project,
    path: &str,
    decl: &Decl,
    src: &str,
) -> Vec<String> {
    let mut resolver = Resolver {
        project,
        src,
        path,
        caller: &decl.id,
        type_path: enclosing_type(project, path, decl),
        locals: vec![HashMap::new()],
        out: Vec::new(),
    };
    for (name, ty) in decl.param_types() {
        let ty = ty.map(|t| resolver.resolve_type(t));
        resolver.bind(name, ty);
    }
    for &body in &decl.bodies {
        resolver.visit(body);
    }
    resolver.out
}

/// The type whose members `decl` can name directly. For a function nested in
/// a method, that is the method's type.
fn enclosing_type(
    project: &Project,
    path: &str,
    decl: &Decl,
) -> Option<String> {
    if decl.type_path.is_some() {
        return decl.type_path.clone();
    }
    let mut scope = decl.enclosing.as_deref()?.strip_prefix(path)?;
    while let Some((outer, _)) = scope.rsplit_once("::") {
        let candidate = outer.strip_prefix("::").unwrap_or(outer);
        if project.has_type(candidate) {
            return Some(candidate.to_string());
        }
        scope = outer;
    }
    None
}

struct Resolver<'a> {
    project: &'a Project,
    src: &'a str,
    /// The calling unit's file.
    path: &'a str,
    /// The calling unit's id.
    caller: &'a str,
    type_path: Option<String>,
    /// Local names by scope, innermost last, with their types if known.
    locals: Vec<HashMap<String, Option<String>>>,
    out: Vec<String>,
}

impl<'a> Resolver<'a> {
    fn text(&self, node: Node) -> &'a str {
        text(node, self.src)
    }

    fn resolve_type(&self, name: &str) -> String {
        self.project.resolve_type(name, self.type_path.as_deref())
    }

    fn bind(&mut self, name: &str, ty: Option<String>) {
        if let Some(scope) = self.locals.last_mut() {
            scope.insert(name.to_string(), ty);
        }
    }

    fn local(&self, name: &str) -> Option<&Option<String>> {
        self.locals.iter().rev().find_map(|scope| scope.get(name))
    }

    fn record(&mut self, ids: Vec<String>) {
        for id in ids {
            if !self.out.contains(&id) {
                self.out.push(id);
            }
        }
    }

    fn visit(&mut self, node: Node) {
        match node.kind() {
            k if is_nested_unit(k) => {}
            "type_annotation"
            | "user_type"
            | "attribute"
            | "modifiers"
            | "directive"
            | "navigation_suffix"
            | "value_argument_label"
            | "key_path_expression"
            | "lambda_function_type" => {}
            "lambda_literal" | "if_statement" | "while_statement"
            | "for_statement" | "switch_entry" | "catch_block"
            | "do_statement" => {
                self.locals.push(HashMap::new());
                self.bind_lambda_params(node);
                self.visit_children(node);
                self.locals.pop();
            }
            "property_declaration" => self.local_variable(node),
            "pattern" => self.bind_pattern(node),
            "call_expression" => self.call(node),
            "constructor_expression" => self.constructor(node),
            "selector_expression" => {
                for name in named_children(node) {
                    self.visit(name);
                }
            }
            "navigation_expression" => {
                let ids = self.member_ids(node, None);
                self.record(ids);
                self.visit_target(node);
            }
            "simple_identifier" if !follows_dot(node) => {
                let ids = self.bare_ids(self.text(node), None);
                self.record(ids);
            }
            "simple_identifier" => {}
            "capture_list_item" => {
                if let Some(value) = node.child_by_field_name("value") {
                    self.visit(value);
                }
            }
            "macro_invocation" => {
                if let Some(suffix) = child_of_kind(node, "call_suffix") {
                    self.arguments(suffix);
                }
            }
            _ => self.visit_children(node),
        }
    }

    /// Visit children in order, binding the names an `if let`, `guard let` or
    /// `while let` introduces as they come up.
    fn visit_children(&mut self, node: Node) {
        let mut cursor = node.walk();
        let children: Vec<Node> = node.children(&mut cursor).collect();
        for (i, &child) in children.iter().enumerate() {
            let field = node.field_name_for_child(i as u32);
            if field == Some("bound_identifier") {
                let ty = self.binding_type(child, &children[i + 1..]);
                self.bind(self.text(child), ty);
            } else if child.is_named() {
                self.visit(child);
            }
        }
    }

    /// The type bound by `let name: T = value`, or by the shorthand
    /// `let name`, given the nodes after the name.
    fn binding_type(&self, name: Node, after: &[Node]) -> Option<String> {
        match after {
            [annotation, ..] if annotation.kind() == "type_annotation" => {
                type_name(*annotation, self.src).map(|t| self.resolve_type(&t))
            }
            [eq, value, ..] if eq.kind() == "=" => self.type_of(*value),
            _ => self.type_of(name),
        }
    }

    fn local_variable(&mut self, node: Node) {
        for binding in bindings(node) {
            if let Some(value) = binding.value {
                self.visit(value);
            }
            let ty = match (binding.annotation, binding.value) {
                (Some(t), _) => {
                    type_name(t, self.src).map(|t| self.resolve_type(&t))
                }
                (None, Some(value)) => self.type_of(value),
                (None, None) => None,
            };
            match binding.pattern.child_by_field_name("bound_identifier") {
                Some(name) => self.bind(self.text(name), ty),
                None => self.bind_pattern(binding.pattern),
            }
        }
        if let Some(body) = child_of_kind(node, "computed_property")
            .or_else(|| child_of_kind(node, "willset_didset_block"))
        {
            self.visit(body);
        }
    }

    /// Bind every name in a pattern, with no type.
    fn bind_pattern(&mut self, node: Node) {
        for child in named_children(node) {
            match child.kind() {
                "simple_identifier" => self.bind(self.text(child), None),
                "pattern" => self.bind_pattern(child),
                _ => {}
            }
        }
    }

    fn bind_lambda_params(&mut self, node: Node) {
        let params = child_of_kind(node, "lambda_function_type")
            .and_then(|t| child_of_kind(t, "lambda_function_type_parameters"));
        for param in params.map(named_children).unwrap_or_default() {
            if let Some(name) = param.child_by_field_name("name") {
                let ty = named_children(param)
                    .into_iter()
                    .find_map(|c| type_name(c, self.src))
                    .map(|t| self.resolve_type(&t));
                self.bind(self.text(name), ty);
            }
        }
    }

    fn call(&mut self, node: Node) {
        let children = named_children(node);
        let Some(&callee) = children.first() else { return };
        let suffix = child_of_kind(node, "call_suffix");
        let args = suffix.map(|s| self.args(s)).unwrap_or_default();
        if is_subscript(suffix) {
            self.visit(callee);
        } else {
            let ids = self.callee_ids(callee, &args);
            self.record(ids);
            match callee.kind() {
                "simple_identifier" | "prefix_expression" => {}
                "navigation_expression" => self.visit_target(callee),
                _ => self.visit(callee),
            }
        }
        if let Some(suffix) = suffix {
            self.arguments(suffix);
        }
    }

    /// `Foo<T>(...)`.
    fn constructor(&mut self, node: Node) {
        let suffix = child_of_kind(node, "constructor_suffix");
        let args = suffix.map(|s| self.args(s)).unwrap_or_default();
        if let Some(name) = node
            .child_by_field_name("constructed_type")
            .and_then(|t| type_name(t, self.src))
        {
            let path = self.resolve_type(&name);
            let ids = self.project.construct(&path, &args, self.path);
            self.record(ids);
        }
        if let Some(suffix) = suffix {
            self.arguments(suffix);
        }
    }

    /// Visit the receiver of a member access.
    fn visit_target(&mut self, navigation: Node) {
        if let Some(target) = navigation.child_by_field_name("target") {
            self.visit(target);
        }
    }

    /// Visit a call's argument values and trailing closures.
    fn arguments(&mut self, suffix: Node) {
        for child in named_children(suffix) {
            match child.kind() {
                "value_arguments" => self.visit_children(child),
                // A labeled trailing closure's label.
                "simple_identifier" => {}
                _ => self.visit(child),
            }
        }
    }

    fn args(&self, suffix: Node) -> Args {
        let mut args = Args::default();
        for child in named_children(suffix) {
            match child.kind() {
                "value_arguments" => {
                    let mut references = 0;
                    for arg in named_children(child) {
                        if arg.kind() != "value_argument" {
                            continue;
                        }
                        let reference =
                            arg.child_by_field_name("reference_specifier");
                        if reference.is_some() {
                            references += 1;
                        }
                        let label = reference
                            .or_else(|| arg.child_by_field_name("name"))
                            .map_or("_", |l| self.text(l));
                        args.labels.push(label.to_string());
                    }
                    args.is_reference = references > 0;
                }
                "lambda_literal" => args.trailing_closures += 1,
                _ => {}
            }
        }
        args
    }

    fn callee_ids(&self, callee: Node, args: &Args) -> Vec<String> {
        match callee.kind() {
            "simple_identifier" => {
                self.bare_ids(self.text(callee), Some(args))
            }
            "navigation_expression" => self.member_ids(callee, Some(args)),
            // `.make(...)`: a static member of a type inferred from context.
            "prefix_expression" => {
                let name = callee
                    .child_by_field_name("target")
                    .filter(|t| t.kind() == "simple_identifier");
                name.map(|n| self.unknown_receiver(self.text(n), args, false))
                    .unwrap_or_default()
            }
            _ => Vec::new(),
        }
    }

    /// The units a bare name refers to; with `args`, one being called.
    fn bare_ids(&self, name: &str, args: Option<&Args>) -> Vec<String> {
        if name == "_" || self.local(name).is_some() {
            return Vec::new();
        }
        if let Some(path) = self.member_scope(name, args) {
            return self.project.unit_ids(&path, name, args, self.path);
        }
        if let Some(global) =
            self.project.global(name, args, self.path, self.caller)
        {
            let unit = Some(global).filter(|m| m.is_unit);
            return unit.map(|m| m.id.clone()).into_iter().collect();
        }
        let Some(args) = args else { return Vec::new() };
        let path = self.resolve_type(name);
        if self.project.has_type(&path) {
            return self.project.construct(&path, args, self.path);
        }
        if self.type_path.is_some() {
            return self.unknown_receiver(name, args, true);
        }
        Vec::new()
    }

    /// The innermost enclosing type with a member `name`.
    fn member_scope(&self, name: &str, args: Option<&Args>) -> Option<String> {
        let mut scope = self.type_path.as_deref();
        while let Some(path) = scope {
            if self.project.member(path, name, args, self.path).is_some() {
                return Some(path.to_string());
            }
            scope = path.rsplit_once("::").map(|(outer, _)| outer);
        }
        None
    }

    /// The units `receiver.name` refers to.
    fn member_ids(&self, node: Node, args: Option<&Args>) -> Vec<String> {
        let Some((target, name)) = self.navigation(node) else {
            return Vec::new();
        };
        if target.kind() == "super_expression" {
            let supers = self.type_path.as_deref().map(|t| {
                self.project
                    .supers(t)
                    .iter()
                    .flat_map(|s| {
                        self.project.unit_ids(s, name, args, self.path)
                    })
                    .collect()
            });
            return supers.unwrap_or_default();
        }
        let receiver = self.type_of(target);
        let Some(path) = &receiver else {
            return args.map_or_else(Vec::new, |args| {
                self.unknown_receiver(name, args, false)
            });
        };
        if let (Some(args), "init") = (args, name) {
            return if target.kind() == "self_expression" {
                self.project.unit_ids(path, name, Some(args), self.path)
            } else {
                self.project.construct(path, args, self.path)
            };
        }
        let nested = format!("{path}::{name}");
        if let Some(args) = args
            && self.project.has_type(&nested)
        {
            return self.project.construct(&nested, args, self.path);
        }
        if self.project.member(path, name, args, self.path).is_some() {
            return self.project.unit_ids(path, name, args, self.path);
        }
        args.map_or_else(Vec::new, |a| self.unknown_receiver(name, a, true))
    }

    fn unknown_receiver(
        &self,
        name: &str,
        args: &Args,
        extensions_only: bool,
    ) -> Vec<String> {
        if !extensions_only && !is_telling_name(name, args) {
            return Vec::new();
        }
        let method =
            self.project.only_method(name, args, extensions_only, self.path);
        method.map(|m| m.id.clone()).into_iter().collect()
    }

    /// The receiver and member name of `receiver.name`.
    fn navigation<'t>(&self, node: Node<'t>) -> Option<(Node<'t>, &'a str)> {
        let name = node
            .child_by_field_name("suffix")?
            .child_by_field_name("suffix")
            .filter(|n| n.kind() == "simple_identifier")?;
        Some((node.child_by_field_name("target")?, self.text(name)))
    }

    /// The type of an expression, as a type path. A type's name has that type
    /// too: static and instance members are not told apart. `None` when the
    /// type is unknown.
    fn type_of(&self, node: Node) -> Option<String> {
        match node.kind() {
            "self_expression" => self.type_path.clone(),
            "simple_identifier" => self.bare_type(self.text(node)),
            "navigation_expression" => {
                let (target, name) = self.navigation(node)?;
                let path = self.type_of(target)?;
                if name == "self" {
                    return Some(path);
                }
                self.nested_or_member_type(&path, name, None)
            }
            "call_expression" => self.call_type(node),
            "constructor_expression" => {
                let ty = node.child_by_field_name("constructed_type")?;
                type_name(ty, self.src).map(|t| self.resolve_type(&t))
            }
            "as_expression" => {
                let ty = node.child_by_field_name("name")?;
                type_name(ty, self.src).map(|t| self.resolve_type(&t))
            }
            "postfix_expression" => {
                self.type_of(node.child_by_field_name("target")?)
            }
            "try_expression" | "await_expression" => {
                self.type_of(node.child_by_field_name("expr")?)
            }
            "nil_coalescing_expression" => {
                self.type_of(node.child_by_field_name("value")?)
            }
            "tuple_expression" => match named_children(node).as_slice() {
                [only] => self.type_of(*only),
                _ => Some(OUTSIDE.to_string()),
            },
            k if k.ends_with("_literal") && k != "lambda_literal" => {
                Some(OUTSIDE.to_string())
            }
            _ => None,
        }
    }

    fn bare_type(&self, name: &str) -> Option<String> {
        if name == "Self" {
            return self.type_path.clone();
        }
        if let Some(ty) = self.local(name) {
            return ty.clone();
        }
        if let Some(path) = self.member_scope(name, None) {
            return self.member_type(&path, name, None);
        }
        if let Some(global) =
            self.project.global(name, None, self.path, self.caller)
        {
            return self.project.type_of(global);
        }
        name.starts_with(char::is_uppercase).then(|| self.resolve_type(name))
    }

    fn call_type(&self, node: Node) -> Option<String> {
        let callee = *named_children(node).first()?;
        let suffix = child_of_kind(node, "call_suffix")?;
        if is_subscript(Some(suffix)) {
            return None;
        }
        let args = self.args(suffix);
        match callee.kind() {
            "simple_identifier" => {
                let name = self.text(callee);
                if self.local(name).is_some() {
                    return None;
                }
                if let Some(path) = self.member_scope(name, Some(&args)) {
                    return self.member_type(&path, name, Some(&args));
                }
                match self.project.global(
                    name,
                    Some(&args),
                    self.path,
                    self.caller,
                ) {
                    Some(global) => self.project.type_of(global),
                    None => self.bare_type(name),
                }
            }
            "navigation_expression" => {
                let (target, name) = self.navigation(callee)?;
                let path = self.type_of(target)?;
                if name == "init" {
                    return Some(path);
                }
                self.nested_or_member_type(&path, name, Some(&args))
            }
            _ => None,
        }
    }

    /// The type of `path.name`: a type nested in `path`, or a member's type.
    fn nested_or_member_type(
        &self,
        path: &str,
        name: &str,
        args: Option<&Args>,
    ) -> Option<String> {
        let nested = format!("{path}::{name}");
        if self.project.has_type(&nested) {
            return Some(nested);
        }
        self.member_type(path, name, args)
    }

    /// The type of a member. `Self` is the receiver's type, and a member the
    /// project does not declare on an outside type is itself from outside.
    fn member_type(
        &self,
        path: &str,
        name: &str,
        args: Option<&Args>,
    ) -> Option<String> {
        match self.project.member(path, name, args, self.path) {
            Some(member) if member.returns_self() => Some(path.to_string()),
            Some(member) => self.project.type_of(member),
            None if self.project.has_type(path) => None,
            None => Some(OUTSIDE.to_string()),
        }
    }
}

/// Whether a method name can identify the type of the value it is called on.
/// Every type has an `init`, so `.init(...)` needs two argument labels.
fn is_telling_name(name: &str, args: &Args) -> bool {
    if name == "init" {
        return args.labels.iter().filter(|l| *l != "_").count() >= 2;
    }
    !COLLECTION_METHODS.contains(&name)
}

/// `a[0]` parses as a call whose arguments are in brackets.
fn is_subscript(suffix: Option<Node>) -> bool {
    suffix
        .and_then(|s| child_of_kind(s, "value_arguments"))
        .and_then(|a| a.child(0))
        .is_some_and(|first| first.kind() == "[")
}

/// Whether a name is an implicit member, `.name`: an enum case or a static
/// member of a type inferred from context.
fn follows_dot(node: Node) -> bool {
    node.prev_sibling().is_some_and(|p| p.kind() == ".")
}
