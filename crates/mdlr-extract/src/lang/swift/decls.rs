//! The declarations of a Swift file: its units, and the stored properties,
//! enum cases and protocol requirements that only matter for resolving
//! calls.
//!
//! Not units: enum cases, stored properties without a closure, protocol
//! requirements (they have no code), initializers with an empty body (a
//! public type needs `public init() {}`), extensions (their members are), local
//! variables, and closures, `#Preview` and other macros. Top-level statements
//! of a script or `main.swift` belong to no unit.

use super::{child_of_kind, is_nested_unit, named_children};
use crate::syntax::text;
use mdlr_core::UnitKind;
use std::collections::HashMap;
use tree_sitter::Node;

/// A parameter, as far as matching a call's argument labels needs it.
#[derive(Debug, Clone)]
pub(super) struct Param {
    /// The argument label, `_` for none.
    pub label: String,
    /// Has a default value.
    pub optional: bool,
    pub variadic: bool,
    /// The name in the body, with its type's name.
    name: String,
    ty: Option<String>,
}

pub(super) struct Decl<'t> {
    /// The unit id. For a type, `path::Outer::Name`.
    pub id: String,
    /// `None` for declarations that are not units.
    pub unit: Option<UnitKind>,
    pub node: Node<'t>,
    pub parent: Option<String>,
    /// The name calls use: no argument labels. `init`, `deinit` and
    /// `subscript` for those.
    pub name: String,
    /// `None` for anything but functions, initializers and subscripts.
    pub params: Option<Vec<Param>>,
    /// The name of a property's type or a function's return type, unless that
    /// is one of the function's type parameters.
    pub ty: Option<String>,
    /// Declared `override`: its name was chosen by a superclass.
    pub is_override: bool,
    /// The type it is a member of, `Outer::Name`; for a type, its own path.
    pub type_path: Option<String>,
    /// For a function nested in a function, the enclosing unit's id.
    pub enclosing: Option<String>,
    /// Set for a class, struct, enum, actor, protocol or extension.
    pub type_decl: Option<TypeDecl>,
    /// The code of the unit. Empty for types.
    pub bodies: Vec<Node<'t>>,
    /// See [`mdlr_core::Unit::forwards_to_super`].
    pub forwards_to_super: bool,
}

pub(super) struct TypeDecl {
    pub is_extension: bool,
    pub is_protocol: bool,
    /// The superclass and protocols it names.
    pub supers: Vec<String>,
}

impl Decl<'_> {
    /// The parameters' names in the body, with their types.
    pub(super) fn param_types(
        &self,
    ) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.params
            .iter()
            .flatten()
            .map(|p| (p.name.as_str(), p.ty.as_deref()))
    }
}

/// The declarations of the file at `path`, in source order.
pub(super) fn file_decls<'t>(
    root: Node<'t>,
    path: &str,
    src: &str,
) -> Vec<Decl<'t>> {
    let mut walker = Walker {
        path,
        src,
        scope: Vec::new(),
        type_depth: 0,
        enclosing: None,
        decls: Vec::new(),
        seen: HashMap::new(),
    };
    walker.members(root);
    walker.decls
}

struct Walker<'a, 't> {
    path: &'a str,
    src: &'a str,
    /// Names of the enclosing types and functions, outermost first.
    scope: Vec<String>,
    /// How many names at the end of `scope` are types. 0 in a function.
    type_depth: usize,
    /// The id of the innermost enclosing function or property.
    enclosing: Option<String>,
    decls: Vec<Decl<'t>>,
    /// How many units have each id so far.
    seen: HashMap<String, usize>,
}

impl<'t> Walker<'_, 't> {
    fn text(&self, node: Node) -> &str {
        text(node, self.src)
    }

    /// The declarations directly in a file or a type's body.
    fn members(&mut self, body: Node<'t>) {
        for node in named_children(body) {
            match node.kind() {
                "class_declaration" | "protocol_declaration" => {
                    self.type_decl(node);
                }
                "function_declaration"
                | "init_declaration"
                | "deinit_declaration"
                | "subscript_declaration"
                | "protocol_function_declaration" => self.function(node),
                "property_declaration" | "protocol_property_declaration" => {
                    self.property(node);
                }
                "enum_entry" => self.enum_cases(node),
                // Statements of a script may hold declarations.
                "ERROR" | "if_statement" | "do_statement" => {
                    self.nested(node);
                }
                _ => {}
            }
        }
    }

    /// The functions and types declared inside a unit's code.
    fn nested(&mut self, node: Node<'t>) {
        for child in named_children(node) {
            match child.kind() {
                "function_declaration" => self.function(child),
                k if is_nested_unit(k) => self.type_decl(child),
                _ => self.nested(child),
            }
        }
    }

    fn type_decl(&mut self, node: Node<'t>) {
        let Some(name_node) = node.child_by_field_name("name") else {
            return;
        };
        let keyword = node
            .child_by_field_name("declaration_kind")
            .map_or("class", |k| k.kind());
        // `extension Outer.Inner` names each enclosing type.
        let names: Vec<String> = match type_name(name_node, self.src) {
            Some(path) => path.split("::").map(str::to_string).collect(),
            None => vec![self.text(name_node).to_string()],
        };
        let supers = named_children(node)
            .into_iter()
            .filter(|c| c.kind() == "inheritance_specifier")
            .filter_map(|c| c.child_by_field_name("inherits_from"))
            .filter_map(|t| type_name(t, self.src))
            .collect();
        let is_extension = keyword == "extension";
        let depth = names.len();
        let outer_depth = std::mem::take(&mut self.type_depth);
        self.scope.extend(names);
        let id = self.scoped_id(None);
        self.push(Decl {
            id,
            unit: (!is_extension).then_some(UnitKind::Struct),
            node,
            parent: None,
            name: self.scope.last().cloned().unwrap_or_default(),
            params: None,
            ty: None,
            is_override: false,
            type_path: Some(self.scope.join("::")),
            enclosing: None,
            type_decl: Some(TypeDecl {
                is_extension,
                is_protocol: keyword == "protocol",
                supers,
            }),
            bodies: Vec::new(),
            forwards_to_super: false,
        });
        self.type_depth = outer_depth + depth;
        let enclosing = self.enclosing.take();
        if let Some(body) = node.child_by_field_name("body") {
            self.members(body);
        }
        self.enclosing = enclosing;
        self.type_depth = outer_depth;
        self.scope.truncate(self.scope.len() - depth);
    }

    fn function(&mut self, node: Node<'t>) {
        let params = self.params(node);
        let name = match node.kind() {
            "init_declaration" => "init",
            "deinit_declaration" => "deinit",
            "subscript_declaration" => "subscript",
            _ => match node.child_by_field_name("name") {
                Some(name) => self.text(name),
                None => return,
            },
        }
        .to_string();
        if name.is_empty() {
            return;
        }
        let is_deinit = name == "deinit";
        let generics = self.type_parameters(node);
        let ty = return_type(node, self.src).filter(|t| !generics.contains(t));
        let labels: String =
            params.iter().map(|p| format!("{}:", p.label)).collect();
        let full_name =
            if is_deinit { name.clone() } else { format!("{name}({labels})") };
        let body = node
            .child_by_field_name("body")
            .or_else(|| child_of_kind(node, "computed_property"))
            .filter(|&b| name != "init" || !named_children(b).is_empty());
        let forwards_to_super = name == "init"
            && body.is_some_and(|b| self.only_forwards(b, &params));
        self.code(
            Decl {
                id: String::new(),
                unit: None,
                node,
                parent: None,
                name,
                params: (!is_deinit).then_some(params),
                ty,
                is_override: self.is_override(node),
                type_path: None,
                enclosing: None,
                type_decl: None,
                bodies: body.into_iter().collect(),
                forwards_to_super,
            },
            &full_name,
        );
    }

    /// The properties one declaration declares (`let a = 1, b = 2`). Only
    /// one with an accessor block or a closure value has code; the unit spans
    /// the declaration.
    fn property(&mut self, node: Node<'t>) {
        let wrapped = self.wrapper_type(node);
        for binding in bindings(node) {
            let Some(name) = binding
                .pattern
                .child_by_field_name("bound_identifier")
                .map(|n| self.text(n).to_string())
            else {
                continue;
            };
            let ty = binding
                .annotation
                .and_then(|t| type_name(t, self.src))
                .or_else(|| wrapped.clone())
                .or_else(|| initial_type(binding.value?, self.src));
            let closure = binding.value.filter(|&v| is_closure_value(v));
            let full_name = name.clone();
            self.code(
                Decl {
                    id: String::new(),
                    unit: None,
                    node,
                    parent: None,
                    name,
                    params: None,
                    ty,
                    is_override: false,
                    type_path: None,
                    enclosing: None,
                    type_decl: None,
                    bodies: closure
                        .into_iter()
                        .chain(binding.accessors)
                        .collect(),
                    forwards_to_super: false,
                },
                &full_name,
            );
        }
    }

    /// `X` in `@Environment(X.self) var x`.
    fn wrapper_type(&self, property: Node) -> Option<String> {
        let modifiers = child_of_kind(property, "modifiers")?;
        named_children(modifiers)
            .into_iter()
            .filter(|a| a.kind() == "attribute")
            .flat_map(named_children)
            .filter(|n| n.kind() == "navigation_expression")
            .find_map(|n| {
                let name = self.text(n).strip_suffix(".self")?;
                Some(name.replace('.', "::"))
            })
    }

    fn enum_cases(&mut self, node: Node<'t>) {
        let ty = self.type_path();
        let mut cursor = node.walk();
        let names: Vec<Node> = node
            .children_by_field_name("name", &mut cursor)
            .filter(|n| n.kind() == "simple_identifier")
            .collect();
        for case in names {
            let name = self.text(case).to_string();
            self.push(Decl {
                id: self.scoped_id(Some(&name)),
                unit: None,
                node,
                parent: None,
                name,
                params: None,
                ty: ty.clone(),
                is_override: false,
                type_path: ty.clone(),
                enclosing: None,
                type_decl: None,
                bodies: Vec::new(),
                forwards_to_super: false,
            });
        }
    }

    /// Add a function or property, a unit when it has code, then the units
    /// nested in that code.
    fn code(&mut self, mut decl: Decl<'t>, full_name: &str) {
        decl.id = self.scoped_id(Some(full_name));
        decl.type_path = self.type_path();
        decl.enclosing = self.enclosing.clone();
        if !decl.bodies.is_empty() {
            let in_type = decl.type_path.is_some();
            decl.unit = Some(if in_type {
                UnitKind::Method
            } else {
                UnitKind::Function
            });
            decl.parent = in_type.then(|| self.scoped_id(None));
        }
        let bodies = decl.bodies.clone();
        let id = self.push(decl);

        let enclosing = self.enclosing.replace(id);
        let type_depth = std::mem::take(&mut self.type_depth);
        self.scope.push(full_name.to_string());
        for body in bodies {
            self.nested(body);
        }
        self.scope.pop();
        self.type_depth = type_depth;
        self.enclosing = enclosing;
    }

    /// Add `decl`, making a unit's id unique in the file. Returns the id.
    fn push(&mut self, mut decl: Decl<'t>) -> String {
        if decl.unit.is_some() {
            let count = self.seen.entry(decl.id.clone()).or_default();
            if *count > 0 {
                decl.id = format!("{}_{count}", decl.id);
            }
            *count += 1;
        }
        let id = decl.id.clone();
        self.decls.push(decl);
        id
    }

    fn scoped_id(&self, name: Option<&str>) -> String {
        std::iter::once(self.path)
            .chain(self.scope.iter().map(String::as_str))
            .chain(name)
            .collect::<Vec<_>>()
            .join("::")
    }

    /// The path of the type whose member is being declared.
    fn type_path(&self) -> Option<String> {
        (self.type_depth > 0).then(|| self.scope.join("::"))
    }

    /// The names of a function's type parameters, `T` in `f<T: P>`.
    fn type_parameters(&self, function: Node) -> Vec<String> {
        child_of_kind(function, "type_parameters")
            .map(named_children)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|p| child_of_kind(p, "type_identifier"))
            .map(|name| self.text(name).to_string())
            .collect()
    }

    fn is_override(&self, function: Node) -> bool {
        child_of_kind(function, "modifiers").is_some_and(|m| {
            named_children(m).iter().any(|&m| self.text(m) == "override")
        })
    }

    fn params(&self, function: Node) -> Vec<Param> {
        let is_subscript = function.kind() == "subscript_declaration";
        let generics = self.type_parameters(function);
        let mut params: Vec<Param> = Vec::new();
        let mut cursor = function.walk();
        for child in function.children(&mut cursor) {
            match child.kind() {
                "parameter" => {
                    let name = child
                        .child_by_field_name("name")
                        .map_or("_", |n| self.text(n));
                    // A subscript's arguments have no labels by default.
                    let label =
                        match child.child_by_field_name("external_name") {
                            Some(label) => self.text(label),
                            None if is_subscript => "_",
                            None => name,
                        };
                    let variadic = child_of_kind(child, "...").is_some();
                    let ty = if variadic {
                        Some("Array".to_string())
                    } else {
                        named_children(child)
                            .into_iter()
                            .rev()
                            .find_map(|c| type_name(c, self.src))
                            .filter(|t| !generics.contains(t))
                    };
                    params.push(Param {
                        label: label.to_string(),
                        optional: false,
                        variadic,
                        name: name.to_string(),
                        ty,
                    });
                }
                "=" => {
                    if let Some(last) = params.last_mut() {
                        last.optional = true;
                    }
                }
                _ => {}
            }
        }
        params
    }

    /// Whether an initializer only calls `super.init(...)`, or is the
    /// `init(coder:)` UIKit makes every view class declare, left
    /// unimplemented with `fatalError(...)`.
    fn only_forwards(&self, body: Node, params: &[Param]) -> bool {
        let statements = child_of_kind(body, "statements").map(named_children);
        let Some([call]) = statements.as_deref() else {
            return false;
        };
        if call.kind() != "call_expression" {
            return false;
        }
        let callee = call.named_child(0).map_or("", |c| self.text(c));
        let is_coder = params.first().is_some_and(|p| p.label == "coder");
        callee == "super.init" || (is_coder && callee == "fatalError")
    }
}

/// One name bound by a `let` or `var`.
pub(super) struct Binding<'t> {
    pub pattern: Node<'t>,
    pub annotation: Option<Node<'t>>,
    pub value: Option<Node<'t>>,
    /// The `{ get set }` or `{ willSet didSet }` block.
    accessors: Option<Node<'t>>,
}

/// The names a `property_declaration` binds, each with what follows it.
pub(super) fn bindings(property: Node) -> Vec<Binding> {
    let mut out: Vec<Binding> = Vec::new();
    let mut cursor = property.walk();
    for (i, child) in property.children(&mut cursor).enumerate() {
        let field = property.field_name_for_child(i as u32);
        if field == Some("name") && child.kind() == "pattern" {
            out.push(Binding {
                pattern: child,
                annotation: None,
                value: None,
                accessors: None,
            });
            continue;
        }
        let Some(binding) = out.last_mut() else { continue };
        match child.kind() {
            "type_annotation" => binding.annotation = Some(child),
            "computed_property" | "willset_didset_block" => {
                binding.accessors = Some(child);
            }
            _ if field == Some("value") => binding.value = Some(child),
            _ => {}
        }
    }
    out
}

/// `{ ... }`, or `{ ... }()`.
fn is_closure_value(value: Node) -> bool {
    match value.kind() {
        "lambda_literal" => true,
        "call_expression" => {
            value.named_child(0).is_some_and(|c| c.kind() == "lambda_literal")
        }
        _ => false,
    }
}

/// The type of a property from its initial value: `Foo` for `Foo(...)`, and
/// for `Foo.shared` on the assumption that it is an instance of `Foo`.
fn initial_type(value: Node, src: &str) -> Option<String> {
    let name = match value.kind() {
        "call_expression" | "constructor_expression" => {
            let callee = value.named_child(0)?;
            match callee.kind() {
                "user_type" => return type_name(callee, src),
                "simple_identifier" => text(callee, src),
                _ => return None,
            }
        }
        "navigation_expression" => {
            let target = value.child_by_field_name("target")?;
            if target.kind() != "simple_identifier" {
                return None;
            }
            text(target, src)
        }
        "array_literal" => "Array",
        "dictionary_literal" => "Dictionary",
        "line_string_literal" => "String",
        "try_expression" | "await_expression" => {
            return initial_type(value.child_by_field_name("expr")?, src);
        }
        _ => return None,
    };
    name.starts_with(char::is_uppercase).then(|| name.to_string())
}

/// The type a function returns: the node after `->`.
fn return_type(function: Node, src: &str) -> Option<String> {
    let mut cursor = function.walk();
    function
        .children(&mut cursor)
        .skip_while(|c| c.kind() != "->")
        .find_map(|c| type_name(c, src))
}

/// The name of the type a type node denotes, `Outer::Inner` for a nested
/// one. Optionals, `some` and `any` are looked through; arrays, dictionaries
/// and functions get a name no project type has.
pub(super) fn type_name(node: Node, src: &str) -> Option<String> {
    match node.kind() {
        "user_type" => {
            let mut cursor = node.walk();
            let parts: Vec<&str> = node
                .children(&mut cursor)
                .filter(|c| c.kind() == "type_identifier")
                .map(|c| text(c, src))
                .collect();
            (!parts.is_empty()).then(|| parts.join("::"))
        }
        "optional_type" | "opaque_type" | "existential_type"
        | "type_annotation" | "tuple_type_item" => {
            named_children(node).into_iter().find_map(|c| type_name(c, src))
        }
        "tuple_type" => match named_children(node).as_slice() {
            [only] => type_name(*only, src),
            _ => Some("()".to_string()),
        },
        "array_type" => Some("Array".to_string()),
        "dictionary_type" => Some("Dictionary".to_string()),
        "function_type" => Some("->".to_string()),
        _ => None,
    }
}
