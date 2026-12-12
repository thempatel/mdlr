//! TypeScript and JavaScript.
//!
//! Units are function declarations, functions and arrows assigned to a
//! variable (`const f = () => ...`), default exports, classes (as structs)
//! and their methods. Ids are `path::name`, with the enclosing function
//! declarations and classes as extra segments: `path::outer::inner`,
//! `path::Class::method`, `path::outer::Class::method`. Getters and setters
//! are `get_<name>` / `set_<name>`, a private method `#m` is `m`, and an
//! anonymous default export is `default`.
//!
//! Function and arrow expressions that are not assigned to a variable
//! (callbacks, object properties, class fields) are not units, and no units
//! are looked for inside them. Their calls belong to the enclosing unit; their
//! complexity is not counted.
//! Methods of class declarations are units, but units are not looked for
//! inside their bodies. Object methods and methods of class expressions are
//! not units; function declarations inside them are, in the enclosing scope.
//! Overload signatures collapse into the implementation's unit.

mod calls;
mod cognitive;

use super::{Language, SourceFile};
use crate::syntax::{new_unit, text};
use crate::tokens::TokenRules;
use mdlr_core::{Unit, UnitKind};
use std::collections::HashSet;
use tree_sitter::Node;

pub(crate) struct TypeScript;

impl Language for TypeScript {
    /// Built-in type names are identifiers, like any other type name.
    fn token_rules(&self) -> TokenRules {
        TokenRules {
            ids: &[
                "string", "number", "boolean", "any", "unknown", "never",
                "object", "symbol", "bigint",
            ],
            skip: &[],
        }
    }

    fn grammar(&self, ext: &str) -> tree_sitter::Language {
        match ext {
            "ts" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            _ => tree_sitter_typescript::LANGUAGE_TSX.into(),
        }
    }

    fn extract(
        &self,
        file: &SourceFile,
        tree: &tree_sitter::Tree,
    ) -> Vec<Unit> {
        let mut extractor = Extractor {
            file,
            path: file.rel.to_string_lossy().replace('\\', "/"),
            scope: Vec::new(),
            units: Vec::new(),
            bodies: Vec::new(),
        };
        extractor.visit(tree.root_node());
        extractor.finish()
    }
}

/// Function expressions: never units on their own and never walked into.
fn is_function_expression(kind: &str) -> bool {
    matches!(
        kind,
        "arrow_function" | "function_expression" | "generator_function"
    )
}

/// Functions whose bodies are not part of the enclosing unit's calls or
/// complexity.
fn is_nested_function(kind: &str) -> bool {
    is_function_expression(kind)
        || matches!(
            kind,
            "function_declaration" | "generator_function_declaration"
        )
}

/// The first named child that is not a comment.
fn first_named_child(node: Node) -> Option<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).find(|c| c.kind() != "comment")
}

/// The function node `value` holds, looking through `as` and `satisfies`.
fn function_value(value: Node) -> Option<Node> {
    match value.kind() {
        k if is_function_expression(k) => Some(value),
        "as_expression" | "satisfies_expression" => {
            function_value(first_named_child(value)?)
        }
        _ => None,
    }
}

struct Extractor<'a, 't> {
    file: &'a SourceFile<'a>,
    /// The file's path with `/` separators, the first segment of every id.
    path: String,
    /// Names of the enclosing function declarations and classes.
    scope: Vec<String>,
    /// Each unit, and whether it comes from a body-less signature
    /// (an overload, an abstract method, an ambient declaration).
    units: Vec<(Unit, bool)>,
    /// Each unit's body, in the order of `units`.
    bodies: Vec<Option<Node<'t>>>,
}

impl<'t> Extractor<'_, 't> {
    fn src(&self) -> &str {
        self.file.text
    }

    fn scoped_id(&self, name: Option<&str>) -> String {
        let mut id = self.path.clone();
        for part in self.scope.iter().map(String::as_str).chain(name) {
            id.push_str("::");
            id.push_str(part);
        }
        id
    }

    fn visit(&mut self, node: Node<'t>) {
        match node.kind() {
            "function_declaration" | "generator_function_declaration" => {
                self.function(node, None);
            }
            "function_signature" => {
                if let Some(name) = self.name(node) {
                    self.add_unit(&name, UnitKind::Function, node, None, None);
                }
            }
            "class_declaration" | "abstract_class_declaration" => {
                self.class(node);
            }
            "variable_declarator" => self.variable_declarator(node),
            "export_statement" => self.export(node),
            k if is_function_expression(k) => {}
            _ => self.visit_children(node),
        }
    }

    fn visit_children(&mut self, node: Node<'t>) {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            self.visit(child);
        }
    }

    /// A function declaration, or a function expression exported as
    /// default (`default` when it has no name). Function declarations nested
    /// in its body get its name as a scope segment.
    fn function(&mut self, node: Node<'t>, default_name: Option<&str>) {
        let Some(name) =
            self.name(node).or_else(|| default_name.map(str::to_string))
        else {
            return;
        };
        let body = node.child_by_field_name("body");
        self.add_unit(&name, UnitKind::Function, node, body, None);
        if let Some(body) = body {
            self.scope.push(name);
            self.visit(body);
            self.scope.pop();
        }
    }

    /// `name = <function>`: a unit spanning the declarator. Anything else is
    /// walked for units in its initializer.
    fn variable_declarator(&mut self, node: Node<'t>) {
        let is_identifier = node
            .child_by_field_name("name")
            .is_some_and(|n| n.kind() == "identifier");
        let name = self.name(node).filter(|_| is_identifier);
        let function =
            node.child_by_field_name("value").and_then(function_value);
        match (name, function) {
            (Some(name), Some(function)) => {
                let body = function.child_by_field_name("body");
                self.add_unit(&name, UnitKind::Function, node, body, None);
            }
            _ => self.visit_children(node),
        }
    }

    fn export(&mut self, node: Node<'t>) {
        let is_default = {
            let mut cursor = node.walk();
            node.children(&mut cursor).any(|c| c.kind() == "default")
        };
        let value = node.child_by_field_name("value");
        match value {
            Some(value) if is_default => match value.kind() {
                "function_expression" | "generator_function" => {
                    self.function(value, Some("default"));
                }
                "class" => self.class(value),
                "arrow_function" => {
                    let body = value.child_by_field_name("body");
                    self.add_unit(
                        "default",
                        UnitKind::Function,
                        node,
                        body,
                        None,
                    );
                }
                _ => self.visit(value),
            },
            _ => self.visit_children(node),
        }
    }

    /// A class declaration or a class exported as default: a struct unit
    /// and one method unit per method. Method bodies are not walked for
    /// units.
    fn class(&mut self, node: Node<'t>) {
        let name = self.name(node).unwrap_or_else(|| "default".to_string());
        let class = self.add_unit(&name, UnitKind::Struct, node, None, None);
        // An abstract class starts at `abstract`, after any decorators.
        let mut cursor = node.walk();
        let abstract_keyword =
            node.children(&mut cursor).find(|c| c.kind() == "abstract");
        if let Some(keyword) = abstract_keyword {
            set_start(class, keyword);
        }
        let Some(body) = node.child_by_field_name("body") else {
            return;
        };
        let parent = self.scoped_id(Some(&name));
        self.scope.push(name);
        let mut cursor = body.walk();
        for member in body.named_children(&mut cursor) {
            if !matches!(
                member.kind(),
                "method_definition"
                    | "method_signature"
                    | "abstract_method_signature"
            ) {
                continue;
            }
            if let Some(name) = self.method_name(member) {
                let body = member.child_by_field_name("body");
                let method = self.add_unit(
                    &name,
                    UnitKind::Method,
                    member,
                    body,
                    Some(parent.clone()),
                );
                method.forwards_to_super = name == "constructor"
                    && body.is_some_and(only_calls_super);
                // A method starts at its first decorator.
                let mut first = member;
                while let Some(prev) = first.prev_named_sibling() {
                    if prev.kind() != "decorator" {
                        break;
                    }
                    first = prev;
                }
                set_start(method, first);
            }
        }
        self.scope.pop();
    }

    /// A method's unit name: `get_`/`set_` prefixed for accessors (except
    /// private ones), `None` for computed names.
    fn method_name(&self, method: Node<'t>) -> Option<String> {
        let name = method.child_by_field_name("name")?;
        let raw = text(name, self.src());
        if raw.is_empty() {
            return None;
        }
        let raw = match name.kind() {
            "private_property_identifier" => {
                return Some(raw.trim_start_matches('#').to_string());
            }
            "property_identifier" => raw.to_string(),
            "string" => raw.get(1..raw.len() - 1).unwrap_or("").to_string(),
            "number" => number_name(raw),
            _ => return None,
        };
        let mut cursor = method.walk();
        let accessor = method
            .children(&mut cursor)
            .take_while(|c| c.id() != name.id())
            .find(|c| !c.is_named() && matches!(c.kind(), "get" | "set"));
        Some(match accessor {
            Some(a) => format!("{}_{raw}", a.kind()),
            None => raw,
        })
    }

    /// The text of `node`'s name field; `None` when it has none, or when
    /// error recovery left it empty.
    fn name(&self, node: Node<'t>) -> Option<String> {
        let name = text(node.child_by_field_name("name")?, self.src());
        (!name.is_empty()).then(|| name.to_string())
    }

    fn add_unit(
        &mut self,
        name: &str,
        kind: UnitKind,
        node: Node<'t>,
        body: Option<Node<'t>>,
        parent: Option<String>,
    ) -> &mut Unit {
        let cognitive = body.map_or(0, cognitive::cognitive);
        let signature = body.is_none() && kind != UnitKind::Struct;
        let unit = new_unit(
            self.scoped_id(Some(name)),
            kind,
            self.file.rel,
            node,
            parent,
            Vec::new(),
            cognitive,
        );
        self.units.push((unit, signature));
        self.bodies.push(body);
        &mut self.units.last_mut().expect("just pushed").0
    }

    /// The units with their calls, keeping a signature only when no
    /// implementation or later signature has its id: overloads precede their
    /// implementation, and of a set of overloads alone the last one is kept.
    fn finish(mut self) -> Vec<Unit> {
        let unit_bodies: HashSet<usize> =
            self.bodies.iter().flatten().map(|b| b.id()).collect();
        for ((unit, _), body) in self.units.iter_mut().zip(&self.bodies) {
            if let Some(body) = body {
                unit.calls = calls::calls(*body, self.file.text, &unit_bodies);
            }
        }
        let implemented: HashSet<String> = self
            .units
            .iter()
            .filter(|(_, signature)| !signature)
            .map(|(u, _)| u.id.clone())
            .collect();
        let mut signatures = HashSet::new();
        let mut units: Vec<Unit> = self
            .units
            .into_iter()
            .rev()
            .filter(|(u, signature)| {
                !signature
                    || (!implemented.contains(&u.id)
                        && signatures.insert(u.id.clone()))
            })
            .map(|(u, _)| u)
            .collect();
        units.reverse();
        units
    }
}

fn set_start(unit: &mut Unit, node: Node) {
    let start = node.start_position();
    unit.span.start_line = start.row + 1;
    unit.span.start_col = start.column;
}

/// A numeric property name as its value prints: `0x10` is `16`, `1.0` is
/// `1`, `10n` is `10`.
fn number_name(raw: &str) -> String {
    let digits: String = raw.chars().filter(|&c| c != '_').collect();
    let digits = digits.strip_suffix('n').unwrap_or(&digits);
    let radix = match digits.get(..2) {
        Some("0x" | "0X") => 16,
        Some("0o" | "0O") => 8,
        Some("0b" | "0B") => 2,
        _ => 10,
    };
    let value = if radix == 10 {
        digits.parse::<f64>().ok()
    } else {
        u64::from_str_radix(&digits[2..], radix).ok().map(|v| v as f64)
    };
    value.map_or_else(|| raw.to_string(), |v| v.to_string())
}

/// Whether a function body's only statement is a `super(...)` call.
fn only_calls_super(body: Node) -> bool {
    let mut cursor = body.walk();
    let mut statements =
        body.named_children(&mut cursor).filter(|n| n.kind() != "comment");
    let (Some(statement), None) = (statements.next(), statements.next())
    else {
        return false;
    };
    statement.kind() == "expression_statement"
        && statement.named_child(0).is_some_and(|call| {
            call.kind() == "call_expression"
                && call
                    .child_by_field_name("function")
                    .is_some_and(|f| f.kind() == "super")
        })
}
