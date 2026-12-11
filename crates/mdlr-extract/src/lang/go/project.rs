//! The project-wide view Go calls are resolved against: which files the go
//! tool would build for `./...` from the root, how import paths map to
//! directories, and each package's top-level declarations with the types
//! their signatures, fields and variables name.

use super::constraints;
use crate::syntax::text;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use tree_sitter::Node;

/// A type as far as call resolution follows it: a named type in a project
/// package (pointers dropped), a slice, array or map (by element type), or
/// a function (by first result type).
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Ty {
    Named { dir: String, name: String },
    Elem(Box<Ty>),
    Func(Box<Ty>),
}

/// A type expression before its package qualifier is resolved.
#[derive(Clone, Debug)]
pub(super) enum RawTy {
    Name(String),
    Qualified(String, String),
    Elem(Box<RawTy>),
    Func(Box<RawTy>),
}

/// The first result type of a function type or signature.
fn first_result(func: Node, src: &str) -> Option<RawTy> {
    let result = func.child_by_field_name("result")?;
    if result.kind() != "parameter_list" {
        return raw_type(result, src);
    }
    let first = result
        .named_children(&mut result.walk())
        .find(|p| p.kind() == "parameter_declaration")?;
    raw_type(first.child_by_field_name("type")?, src)
}

/// The type a type expression names. Accepts expression nodes too
/// (`identifier`, `selector_expression`), as in `new(T)` or `T(x)`.
pub(super) fn raw_type(node: Node, src: &str) -> Option<RawTy> {
    match node.kind() {
        "type_identifier" | "identifier" => {
            Some(RawTy::Name(text(node, src).to_string()))
        }
        "qualified_type" => Some(RawTy::Qualified(
            text(node.child_by_field_name("package")?, src).to_string(),
            text(node.child_by_field_name("name")?, src).to_string(),
        )),
        "selector_expression" => {
            let operand = node.child_by_field_name("operand")?;
            (operand.kind() == "identifier").then(|| {
                let field = node.child_by_field_name("field")?;
                Some(RawTy::Qualified(
                    text(operand, src).to_string(),
                    text(field, src).to_string(),
                ))
            })?
        }
        "pointer_type" | "parenthesized_type" | "parenthesized_expression" => {
            raw_type(node.named_child(0)?, src)
        }
        "unary_expression" => {
            raw_type(node.child_by_field_name("operand")?, src)
        }
        "generic_type" => raw_type(node.child_by_field_name("type")?, src),
        "slice_type" | "array_type" | "implicit_length_array_type" => {
            Some(RawTy::Elem(Box::new(raw_type(
                node.child_by_field_name("element")?,
                src,
            )?)))
        }
        "map_type" => Some(RawTy::Elem(Box::new(raw_type(
            node.child_by_field_name("value")?,
            src,
        )?))),
        "function_type" => {
            Some(RawTy::Func(Box::new(first_result(node, src)?)))
        }
        _ => None,
    }
}

/// How a file names the packages it imports.
#[derive(Default)]
pub(super) struct Imports {
    /// Import name → package directory; `None` for packages outside the
    /// project.
    by_name: HashMap<String, Option<String>>,
    /// Directories of dot-imported project packages.
    pub dot: Vec<String>,
}

impl Imports {
    /// `Some(dir)` for a project package, `Some(None)` for another import,
    /// `None` when `name` is not an import name.
    pub(super) fn get(&self, name: &str) -> Option<Option<&str>> {
        self.by_name.get(name).map(|d| d.as_deref())
    }
}

/// The `(name, path)` of each import spec in a file.
pub(super) fn import_specs(
    root: Node,
    src: &str,
) -> Vec<(Option<String>, String)> {
    let mut specs = Vec::new();
    let mut cursor = root.walk();
    for decl in root.named_children(&mut cursor) {
        if decl.kind() != "import_declaration" {
            continue;
        }
        let mut stack = vec![decl];
        while let Some(node) = stack.pop() {
            if node.kind() == "import_spec" {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| text(n, src).to_string());
                if let Some(path) = node.child_by_field_name("path") {
                    let path =
                        text(path, src).trim_matches(['"', '`']).to_string();
                    specs.push((name, path));
                }
            } else {
                let mut inner = node.walk();
                stack.extend(node.named_children(&mut inner));
            }
        }
    }
    specs
}

/// A function or method: the file declaring it and its result types.
pub(super) struct Func {
    pub file: String,
    pub results: Vec<Option<Ty>>,
}

#[derive(Default)]
pub(super) struct TypeInfo {
    /// Named fields, and embedded fields under their type's name.
    pub fields: HashMap<String, Option<Ty>>,
    pub embedded: Vec<Ty>,
    /// The target of `type A = B`.
    pub alias: Option<Ty>,
    /// An interface's methods, with their result types.
    pub interface_methods: HashMap<String, Vec<Option<Ty>>>,
    /// The first result type of a type defined as a function type.
    pub func_result: Option<Ty>,
}

#[derive(Default)]
pub(super) struct Package {
    pub name: String,
    pub funcs: HashMap<String, Func>,
    /// Receiver type name → method name → method.
    pub methods: HashMap<String, HashMap<String, Func>>,
    pub types: HashMap<String, TypeInfo>,
    /// Package-level variables and constants, with the declared type or the
    /// initializer the type can be worked out from.
    pub vars: HashMap<String, Option<VarExpr>>,
}

/// What a package-level variable's type is worked out from: its declared
/// type, or an initializer made of names, field accesses, calls and
/// composite literals (`New().WithColor(c)`, `pkg.Default`, `&T{}`).
#[derive(Debug)]
pub(super) enum VarExpr {
    Type(Ty),
    /// A function, type or variable `name` of the package in `dir`.
    Name {
        dir: String,
        name: String,
    },
    Field(Box<VarExpr>, String),
    Call(Box<VarExpr>),
}

/// A [`VarExpr`] before its package qualifiers are resolved.
#[derive(Debug)]
enum RawExpr {
    Type(RawTy),
    Name(String),
    Selector(Box<RawExpr>, String),
    Call(Box<RawExpr>),
}

fn raw_expr(node: Node, src: &str) -> Option<RawExpr> {
    match node.kind() {
        "composite_literal" => Some(RawExpr::Type(raw_type(
            node.child_by_field_name("type")?,
            src,
        )?)),
        "unary_expression"
            if node.child_by_field_name("operator")?.kind() == "&" =>
        {
            raw_expr(node.child_by_field_name("operand")?, src)
        }
        "parenthesized_expression" => raw_expr(node.named_child(0)?, src),
        "identifier" => Some(RawExpr::Name(text(node, src).to_string())),
        "selector_expression" => Some(RawExpr::Selector(
            Box::new(raw_expr(node.child_by_field_name("operand")?, src)?),
            text(node.child_by_field_name("field")?, src).to_string(),
        )),
        "call_expression" => Some(RawExpr::Call(Box::new(raw_expr(
            node.child_by_field_name("function")?,
            src,
        )?))),
        _ => None,
    }
}

/// What a selector names on a value of some type.
pub(super) enum Member<'a> {
    /// A method, with the name of the type declaring it (an embedded type's
    /// for a promoted method).
    Method {
        type_name: &'a str,
        func: &'a Func,
    },
    /// A method of an interface, with its result types.
    InterfaceMethod(&'a [Option<Ty>]),
    Field(Option<Ty>),
}

pub(super) struct Project {
    included: HashSet<PathBuf>,
    /// (module path, module directory relative to the root), longest path
    /// first.
    modules: Vec<(String, String)>,
    packages: HashMap<String, Package>,
}

impl Project {
    pub(super) fn new(root: &Path, files: &[PathBuf]) -> Self {
        let mut modules = Vec::new();
        let mut nested_modules = HashSet::new();
        for rel in files {
            if rel.file_name().is_some_and(|n| n == "go.mod") {
                let dir = dir_of(rel);
                if let Some(path) = module_path(&root.join(rel)) {
                    modules.push((path, dir.clone()));
                }
                if !dir.is_empty() {
                    nested_modules.insert(dir);
                }
            }
        }
        // The module the root belongs to, through its own go.mod or one
        // above it. Without one, every module under the root is extracted.
        let mut has_main_module =
            modules.iter().any(|(_, dir)| dir.is_empty());
        if !has_main_module && let Some(path) = ancestor_module(root) {
            modules.push((path, String::new()));
            has_main_module = true;
        }
        modules.sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));

        let decls: Vec<FileDecls> = files
            .par_iter()
            .filter(|rel| {
                is_candidate(rel)
                    && !(has_main_module
                        && in_nested_module(rel, &nested_modules))
            })
            .filter_map(|rel| FileDecls::read(root, rel))
            .collect();

        let mut project = Project {
            included: decls.iter().map(|d| d.rel.clone()).collect(),
            modules,
            packages: HashMap::new(),
        };
        // Names first: resolving a type name needs to know which package
        // (own or dot-imported) declares it.
        for d in &decls {
            let package = project.packages.entry(d.dir.clone()).or_default();
            package.name = d.package.clone();
            for (name, _) in &d.types {
                package.types.insert(name.clone(), TypeInfo::default());
            }
        }
        for d in decls {
            project.add(d);
        }
        project
    }

    pub(super) fn includes(&self, rel: &Path) -> bool {
        self.included.contains(rel)
    }

    pub(super) fn package(&self, dir: &str) -> Option<&Package> {
        self.packages.get(dir)
    }

    /// The directory of a project package, by import path.
    fn import_dir(&self, path: &str) -> Option<String> {
        for (module, dir) in &self.modules {
            let rest = if path == module {
                ""
            } else if let Some(rest) = path
                .strip_prefix(module.as_str())
                .and_then(|r| r.strip_prefix('/'))
            {
                rest
            } else {
                continue;
            };
            let dir = match (dir.is_empty(), rest.is_empty()) {
                (_, true) => dir.clone(),
                (true, false) => rest.to_string(),
                (false, false) => format!("{dir}/{rest}"),
            };
            return self.packages.contains_key(&dir).then_some(dir);
        }
        None
    }

    pub(super) fn imports(
        &self,
        specs: &[(Option<String>, String)],
    ) -> Imports {
        let mut imports = Imports::default();
        for (name, path) in specs {
            let dir = self.import_dir(path);
            match name.as_deref() {
                Some("_") => {}
                Some(".") => imports.dot.extend(dir),
                Some(name) => {
                    imports.by_name.insert(name.to_string(), dir);
                }
                None => {
                    let name = match &dir {
                        Some(dir) => self.packages[dir].name.clone(),
                        None => guess_package_name(path),
                    };
                    imports.by_name.insert(name, dir);
                }
            }
        }
        imports
    }

    /// Resolve a type expression written in package `dir` with `imports`.
    pub(super) fn resolve(
        &self,
        raw: &RawTy,
        dir: &str,
        imports: &Imports,
    ) -> Option<Ty> {
        match raw {
            RawTy::Name(name) => {
                let declares = |d: &str| {
                    self.packages
                        .get(d)
                        .is_some_and(|p| p.types.contains_key(name))
                };
                let dir = match imports
                    .dot
                    .iter()
                    .find(|d| !declares(dir) && declares(d))
                {
                    Some(dot) => dot,
                    None => dir,
                };
                Some(Ty::Named { dir: dir.to_string(), name: name.clone() })
            }
            RawTy::Qualified(pkg, name) => Some(Ty::Named {
                dir: imports.get(pkg)??.to_string(),
                name: name.clone(),
            }),
            RawTy::Elem(elem) => {
                Some(Ty::Elem(Box::new(self.resolve(elem, dir, imports)?)))
            }
            RawTy::Func(result) => {
                Some(Ty::Func(Box::new(self.resolve(result, dir, imports)?)))
            }
        }
    }

    fn resolve_expr(
        &self,
        raw: &RawExpr,
        dir: &str,
        imports: &Imports,
    ) -> Option<VarExpr> {
        Some(match raw {
            RawExpr::Type(ty) => {
                VarExpr::Type(self.resolve(ty, dir, imports)?)
            }
            RawExpr::Name(name) => {
                VarExpr::Name { dir: dir.to_string(), name: name.clone() }
            }
            RawExpr::Selector(operand, field) => match &**operand {
                RawExpr::Name(pkg) if imports.get(pkg).is_some() => {
                    VarExpr::Name {
                        dir: imports.get(pkg)??.to_string(),
                        name: field.clone(),
                    }
                }
                operand => VarExpr::Field(
                    Box::new(self.resolve_expr(operand, dir, imports)?),
                    field.clone(),
                ),
            },
            RawExpr::Call(callee) => VarExpr::Call(Box::new(
                self.resolve_expr(callee, dir, imports)?,
            )),
        })
    }

    /// The type of the package-level variable `name` in package `dir`.
    pub(super) fn var_type(&self, dir: &str, name: &str) -> Option<Ty> {
        self.var_type_at(dir, name, 0)
    }

    fn var_type_at(&self, dir: &str, name: &str, depth: usize) -> Option<Ty> {
        let expr = self.packages.get(dir)?.vars.get(name)?.as_ref()?;
        self.eval(expr, depth + 1)
    }

    fn eval(&self, expr: &VarExpr, depth: usize) -> Option<Ty> {
        if depth > 8 {
            return None;
        }
        match expr {
            VarExpr::Type(ty) => Some(ty.clone()),
            VarExpr::Name { dir, name } => self.var_type_at(dir, name, depth),
            VarExpr::Field(operand, field) => {
                match self.eval_member(operand, field, depth)? {
                    Member::Field(ty) => ty,
                    _ => None,
                }
            }
            VarExpr::Call(callee) => match &**callee {
                VarExpr::Type(ty) => Some(ty.clone()),
                VarExpr::Name { dir, name } => {
                    let package = self.packages.get(dir)?;
                    if let Some(f) = package.funcs.get(name) {
                        return f.results.first().cloned().flatten();
                    }
                    package.types.contains_key(name).then(|| Ty::Named {
                        dir: dir.clone(),
                        name: name.clone(),
                    })
                }
                VarExpr::Field(operand, method) => {
                    match self.eval_member(operand, method, depth)? {
                        Member::Method { func, .. } => {
                            func.results.first().cloned().flatten()
                        }
                        Member::InterfaceMethod(results) => {
                            results.first().cloned().flatten()
                        }
                        Member::Field(_) => None,
                    }
                }
                VarExpr::Call(_) => None,
            },
        }
    }

    fn eval_member(
        &self,
        operand: &VarExpr,
        name: &str,
        depth: usize,
    ) -> Option<Member<'_>> {
        let Ty::Named { dir, name: type_name } =
            self.eval(operand, depth + 1)?
        else {
            return None;
        };
        self.member(&dir, &type_name, name)
    }

    /// The method or field `name` of type `dir.type_name`, looking through
    /// aliases and embedded fields.
    pub(super) fn member(
        &self,
        dir: &str,
        type_name: &str,
        name: &str,
    ) -> Option<Member<'_>> {
        self.member_at(dir, type_name, name, 0)
    }

    fn member_at(
        &self,
        dir: &str,
        type_name: &str,
        name: &str,
        depth: usize,
    ) -> Option<Member<'_>> {
        if depth > 4 {
            return None;
        }
        let package = self.packages.get(dir)?;
        if let Some((type_name, func)) = package
            .methods
            .get_key_value(type_name)
            .and_then(|(t, methods)| Some((t, methods.get(name)?)))
        {
            return Some(Member::Method { type_name, func });
        }
        let info = package.types.get(type_name)?;
        if let Some(Ty::Named { dir, name: target }) = &info.alias {
            return self.member_at(dir, target, name, depth + 1);
        }
        if let Some(ty) = info.fields.get(name) {
            return Some(Member::Field(ty.clone()));
        }
        if let Some(results) = info.interface_methods.get(name) {
            return Some(Member::InterfaceMethod(results));
        }
        info.embedded.iter().find_map(|e| match e {
            Ty::Named { dir, name: embedded } => {
                self.member_at(dir, embedded, name, depth + 1)
            }
            Ty::Elem(_) | Ty::Func(_) => None,
        })
    }

    /// The type a call of a value of type `ty` returns: the first result of
    /// a function type, directly or through a named type defined as one.
    pub(super) fn call_result(&self, ty: &Ty) -> Option<Ty> {
        match ty {
            Ty::Func(result) => Some((**result).clone()),
            Ty::Named { dir, name } => {
                let info = self.packages.get(dir)?.types.get(name)?;
                match &info.alias {
                    Some(alias) => self.call_result(alias),
                    None => info.func_result.clone(),
                }
            }
            Ty::Elem(_) => None,
        }
    }

    fn add(&mut self, d: FileDecls) {
        let imports = self.imports(&d.imports);
        let file = d.rel.to_string_lossy().into_owned();
        let resolve = |raw: &Option<RawTy>| {
            raw.as_ref().and_then(|r| self.resolve(r, &d.dir, &imports))
        };
        let func = |results: &[Option<RawTy>]| Func {
            file: file.clone(),
            results: results.iter().map(resolve).collect(),
        };
        let funcs: Vec<_> =
            d.funcs.iter().map(|(name, r)| (name.clone(), func(r))).collect();
        let methods: Vec<_> = d
            .methods
            .iter()
            .map(|(t, name, r)| (t.clone(), name.clone(), func(r)))
            .collect();
        let types: Vec<_> = d
            .types
            .iter()
            .map(|(name, raw)| {
                let info = TypeInfo {
                    fields: raw
                        .fields
                        .iter()
                        .map(|(f, t)| (f.clone(), resolve(t)))
                        .collect(),
                    embedded: raw
                        .embedded
                        .iter()
                        .filter_map(|t| resolve(&Some(t.clone())))
                        .collect(),
                    alias: resolve(&raw.alias),
                    interface_methods: raw
                        .interface_methods
                        .iter()
                        .map(|(m, r)| {
                            (m.clone(), r.iter().map(resolve).collect())
                        })
                        .collect(),
                    func_result: resolve(&raw.func_result),
                };
                (name.clone(), info)
            })
            .collect();
        let vars: Vec<_> = d
            .vars
            .iter()
            .map(|(name, e)| {
                (
                    name.clone(),
                    e.as_ref()
                        .and_then(|e| self.resolve_expr(e, &d.dir, &imports)),
                )
            })
            .collect();

        let package = self.packages.entry(d.dir).or_default();
        package.funcs.extend(funcs);
        for (t, name, f) in methods {
            package.methods.entry(t).or_default().insert(name, f);
        }
        package.types.extend(types);
        package.vars.extend(vars);
    }
}

/// The directory part of a relative path, with `/` separators.
pub(super) fn dir_of(rel: &Path) -> String {
    rel.parent()
        .map(|p| {
            p.components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/")
        })
        .unwrap_or_default()
}

/// A `.go` file that `go build ./...` would consider by its path alone: not
/// a test, not under `testdata`, `vendor` or a `.`/`_` directory, not named
/// like generated code, and matching this machine's `_GOOS`/`_GOARCH`.
fn is_candidate(rel: &Path) -> bool {
    let Some(name) = rel.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if !name.ends_with(".go")
        || name.ends_with("_test.go")
        || name.ends_with(".pb.go")
        || name.ends_with("_gen.go")
        || name.starts_with(['.', '_'])
    {
        return false;
    }
    let skip_dir = |c: std::path::Component| {
        let c = c.as_os_str().to_string_lossy();
        c == "testdata" || c == "vendor" || c.starts_with(['.', '_'])
    };
    if rel.parent().is_some_and(|p| p.components().any(skip_dir)) {
        return false;
    }
    constraints::file_name_matches(name)
}

/// Whether a directory between the root and `rel` holds its own `go.mod`.
fn in_nested_module(rel: &Path, nested_modules: &HashSet<String>) -> bool {
    let dir = dir_of(rel);
    let mut prefix = String::new();
    for part in dir.split('/').filter(|p| !p.is_empty()) {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(part);
        if nested_modules.contains(&prefix) {
            return true;
        }
    }
    false
}

/// The module path a `go.mod` declares.
fn module_path(go_mod: &Path) -> Option<String> {
    let text = std::fs::read_to_string(go_mod).ok()?;
    text.lines().find_map(|line| {
        let line = line.split("//").next().unwrap_or("").trim();
        let rest = line.strip_prefix("module")?;
        if !rest.starts_with([' ', '\t', '"']) {
            return None;
        }
        Some(rest.trim().trim_matches(['"', '`']).to_string())
    })
}

/// The import path of `root` when a `go.mod` above it makes it part of a
/// module.
fn ancestor_module(root: &Path) -> Option<String> {
    let ancestor =
        root.ancestors().skip(1).find(|a| a.join("go.mod").is_file())?;
    let module = module_path(&ancestor.join("go.mod"))?;
    let rel = root.strip_prefix(ancestor).ok()?;
    let rel: Vec<_> =
        rel.components().map(|c| c.as_os_str().to_string_lossy()).collect();
    Some(format!("{module}/{}", rel.join("/")))
}

/// The usual package name of an import path outside the project: its last
/// element, without a `go-` prefix, `-go` suffix or `.vN` suffix, skipping a
/// trailing major version element.
fn guess_package_name(path: &str) -> String {
    let mut parts = path.rsplit('/');
    let mut last = parts.next().unwrap_or(path);
    let is_version = |p: &str| {
        p.len() > 1
            && p.starts_with('v')
            && p[1..].bytes().all(|b| b.is_ascii_digit())
    };
    if is_version(last) {
        last = parts.next().unwrap_or(last);
    }
    let last = last.strip_prefix("go-").unwrap_or(last);
    let last = last.strip_suffix("-go").unwrap_or(last);
    let last = last.split('.').next().unwrap_or(last);
    last.replace('-', "_")
}

/// A struct's fields before their types are resolved.
#[derive(Default)]
struct RawTypeInfo {
    fields: Vec<(String, Option<RawTy>)>,
    embedded: Vec<RawTy>,
    alias: Option<RawTy>,
    interface_methods: Vec<(String, Vec<Option<RawTy>>)>,
    func_result: Option<RawTy>,
}

/// The top-level declarations of one built file.
struct FileDecls {
    rel: PathBuf,
    dir: String,
    package: String,
    imports: Vec<(Option<String>, String)>,
    funcs: Vec<(String, Vec<Option<RawTy>>)>,
    methods: Vec<(String, String, Vec<Option<RawTy>>)>,
    types: Vec<(String, RawTypeInfo)>,
    vars: Vec<(String, Option<RawExpr>)>,
}

impl FileDecls {
    /// `None` when the file is generated or its build constraint excludes
    /// it.
    fn read(root: &Path, rel: &Path) -> Option<Self> {
        let bytes = std::fs::read(root.join(rel)).ok()?;
        let src = String::from_utf8_lossy(&bytes);
        let header = constraints::header(&src);
        if header.generated || !header.builds {
            return None;
        }
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&tree_sitter_go::LANGUAGE.into()).ok()?;
        let tree = parser.parse(src.as_bytes(), None)?;
        let root_node = tree.root_node();
        let mut decls = FileDecls {
            rel: rel.to_path_buf(),
            dir: dir_of(rel),
            package: String::new(),
            imports: import_specs(root_node, &src),
            funcs: Vec::new(),
            methods: Vec::new(),
            types: Vec::new(),
            vars: Vec::new(),
        };
        let mut cursor = root_node.walk();
        for node in root_node.named_children(&mut cursor) {
            decls.add(node, &src);
        }
        Some(decls)
    }

    fn add(&mut self, node: Node, src: &str) {
        match node.kind() {
            "package_clause" => {
                if let Some(name) = node.named_child(0) {
                    self.package = text(name, src).to_string();
                }
            }
            "function_declaration" => {
                if let Some(name) = node.child_by_field_name("name") {
                    self.funcs.push((
                        text(name, src).to_string(),
                        results(node, src),
                    ));
                }
            }
            "method_declaration" => {
                let receiver = node.child_by_field_name("receiver");
                let name = node.child_by_field_name("name");
                if let (Some(type_name), Some(name)) =
                    (receiver.and_then(|r| receiver_type_name(r, src)), name)
                {
                    self.methods.push((
                        type_name.to_string(),
                        text(name, src).to_string(),
                        results(node, src),
                    ));
                }
            }
            "type_declaration" => {
                let mut cursor = node.walk();
                for spec in node.named_children(&mut cursor) {
                    let Some(name) = spec.child_by_field_name("name") else {
                        continue;
                    };
                    let Some(ty) = spec.child_by_field_name("type") else {
                        continue;
                    };
                    let info = match spec.kind() {
                        "type_alias" => RawTypeInfo {
                            alias: raw_type(ty, src),
                            ..Default::default()
                        },
                        _ if ty.kind() == "struct_type" => {
                            struct_fields(ty, src)
                        }
                        _ if ty.kind() == "interface_type" => {
                            interface_methods(ty, src)
                        }
                        _ if ty.kind() == "function_type" => RawTypeInfo {
                            func_result: first_result(ty, src),
                            ..Default::default()
                        },
                        _ => RawTypeInfo::default(),
                    };
                    self.types.push((text(name, src).to_string(), info));
                }
            }
            "var_declaration" | "const_declaration" => {
                let mut stack = vec![node];
                while let Some(n) = stack.pop() {
                    match n.kind() {
                        "var_spec" | "const_spec" => {
                            self.vars.extend(spec_values(n, src))
                        }
                        _ => {
                            let mut cursor = n.walk();
                            stack.extend(n.named_children(&mut cursor));
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// The receiver type name of a method declaration's receiver list: `T`,
/// `*T` or `T[P]` with one type parameter. `None` for other forms.
pub(super) fn receiver_type_name<'a>(
    receiver: Node,
    src: &'a str,
) -> Option<&'a str> {
    let param = receiver
        .named_children(&mut receiver.walk())
        .find(|c| c.kind() == "parameter_declaration")?;
    let mut ty = param.child_by_field_name("type")?;
    if ty.kind() == "pointer_type" {
        ty = ty.named_child(0)?;
    }
    if ty.kind() == "generic_type" {
        let args = ty.child_by_field_name("type_arguments")?;
        if args.named_child_count() != 1 {
            return None;
        }
        ty = ty.child_by_field_name("type")?;
    }
    (ty.kind() == "type_identifier").then(|| text(ty, src))
}

/// The result types of a function or method declaration.
fn results(func: Node, src: &str) -> Vec<Option<RawTy>> {
    let Some(result) = func.child_by_field_name("result") else {
        return Vec::new();
    };
    if result.kind() != "parameter_list" {
        return vec![raw_type(result, src)];
    }
    let mut out = Vec::new();
    let mut cursor = result.walk();
    for param in result.named_children(&mut cursor) {
        if param.kind() != "parameter_declaration" {
            continue;
        }
        let ty =
            param.child_by_field_name("type").and_then(|t| raw_type(t, src));
        let names =
            param.children_by_field_name("name", &mut param.walk()).count();
        for _ in 0..names.max(1) {
            out.push(ty.clone());
        }
    }
    out
}

fn struct_fields(struct_type: Node, src: &str) -> RawTypeInfo {
    let mut info = RawTypeInfo::default();
    let Some(list) = struct_type.named_child(0) else { return info };
    let mut cursor = list.walk();
    for field in list.named_children(&mut cursor) {
        if field.kind() != "field_declaration" {
            continue;
        }
        let ty =
            field.child_by_field_name("type").and_then(|t| raw_type(t, src));
        let mut names = field.walk();
        let names: Vec<_> = field
            .children_by_field_name("name", &mut names)
            .map(|n| text(n, src).to_string())
            .collect();
        if names.is_empty() {
            if let Some(ty) = ty {
                let name = match &ty {
                    RawTy::Name(n) | RawTy::Qualified(_, n) => n.clone(),
                    RawTy::Elem(_) | RawTy::Func(_) => continue,
                };
                info.fields.push((name, Some(ty.clone())));
                info.embedded.push(ty);
            }
        } else {
            info.fields.extend(names.into_iter().map(|n| (n, ty.clone())));
        }
    }
    info
}

/// An interface's methods and embedded interfaces.
fn interface_methods(interface: Node, src: &str) -> RawTypeInfo {
    let mut info = RawTypeInfo::default();
    let mut cursor = interface.walk();
    for elem in interface.named_children(&mut cursor) {
        match elem.kind() {
            "method_elem" => {
                if let Some(name) = elem.child_by_field_name("name") {
                    info.interface_methods.push((
                        text(name, src).to_string(),
                        results(elem, src),
                    ));
                }
            }
            "type_elem" => {
                if let Some(ty) =
                    elem.named_child(0).and_then(|t| raw_type(t, src))
                {
                    info.embedded.push(ty);
                }
            }
            _ => {}
        }
    }
    info
}

/// The names a `var`/`const` spec declares, each with its declared type or
/// its initializer.
fn spec_values(spec: Node, src: &str) -> Vec<(String, Option<RawExpr>)> {
    let declared = spec.child_by_field_name("type");
    let values: Vec<Node> = spec
        .child_by_field_name("value")
        .map(|v| v.named_children(&mut v.walk()).collect())
        .unwrap_or_default();
    spec.children_by_field_name("name", &mut spec.walk())
        .enumerate()
        .map(|(i, name)| {
            let expr = match declared {
                Some(ty) => raw_type(ty, src).map(RawExpr::Type),
                None => values.get(i).and_then(|v| raw_expr(*v, src)),
            };
            (text(name, src).to_string(), expr)
        })
        .collect()
}
