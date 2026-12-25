//! Every declaration of the project, indexed by type and name, so that a call
//! in one file can be resolved to a unit in another.
//!
//! A type is identified by its path, `Outer::Inner`, without its module or
//! file: extensions in any file add to the same type. Two targets that each
//! declare a type of the same name therefore share one entry, and lookups
//! prefer the declaration closest to the calling file.

use super::decls::{self, Decl, Param};
use super::{is_project_source, unit_path};
use mdlr_core::UnitKind;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

/// Something a call or a name can refer to.
#[derive(Debug)]
pub(super) struct Member {
    pub id: String,
    file: String,
    name: String,
    /// `None` for properties and enum cases.
    params: Option<Vec<Param>>,
    /// The type of the property or the call's result, as written.
    ty: Option<String>,
    /// The type it is declared in, where `ty` is looked up from.
    owner: Option<String>,
    enclosing: Option<String>,
    is_override: bool,
    pub is_unit: bool,
}

impl Member {
    pub(super) fn returns_self(&self) -> bool {
        self.ty.as_deref() == Some("Self")
    }
}

#[derive(Default)]
struct Type {
    /// The unit ids and files of its declarations. Empty for a type from
    /// outside the project that the project extends.
    declared: Vec<(String, String)>,
    is_protocol: bool,
    supers: Vec<String>,
    members: HashMap<String, Vec<Member>>,
}

/// The arguments of a call.
#[derive(Debug, Default)]
pub(super) struct Args {
    /// The label of each argument in parentheses, `_` for none.
    pub labels: Vec<String>,
    pub trailing_closures: usize,
    /// The parentheses only name the function: `tap(_:)`.
    pub is_reference: bool,
}

#[derive(Default)]
pub(super) struct Project {
    types: HashMap<String, Type>,
    /// Type paths by last segment.
    types_by_name: HashMap<String, Vec<String>>,
    /// Protocol path → the types that declare conformance to it.
    conformers: HashMap<String, Vec<String>>,
    /// Functions and variables outside any type, functions nested in others
    /// included.
    globals: HashMap<String, Vec<Member>>,
    /// Paths of the types that have a function of each name.
    owners: HashMap<String, Vec<String>>,
}

/// What one file adds to the index.
#[derive(Default)]
struct FileIndex {
    types: Vec<(String, Type)>,
    members: Vec<Member>,
}

impl Project {
    pub(super) fn new(root: &Path, files: &[PathBuf]) -> Self {
        let mut sources: Vec<&PathBuf> =
            files.iter().filter(|f| is_project_source(f)).collect();
        sources.sort();
        let indexes: Vec<FileIndex> = sources
            .par_iter()
            .filter_map(|rel| index_file(root, rel))
            .collect();
        let mut project = Project::default();
        for index in indexes {
            project.add(index);
        }
        project.link();
        project
    }

    fn add(&mut self, index: FileIndex) {
        for (path, ty) in index.types {
            let entry = self.types.entry(path).or_default();
            entry.declared.extend(ty.declared);
            entry.is_protocol |= ty.is_protocol;
            entry.supers.extend(ty.supers);
        }
        for member in index.members {
            let by_name = match &member.owner {
                Some(owner) => {
                    &mut self.types.entry(owner.clone()).or_default().members
                }
                None => &mut self.globals,
            };
            by_name.entry(member.name.clone()).or_default().push(member);
        }
    }

    /// Fill the maps derived from `types`.
    fn link(&mut self) {
        let mut paths: Vec<&String> = self.types.keys().collect();
        paths.sort();
        let mut types_by_name: HashMap<String, Vec<String>> = HashMap::new();
        let mut conformers: HashMap<String, Vec<String>> = HashMap::new();
        let mut owners: HashMap<String, Vec<String>> = HashMap::new();
        for path in paths {
            let ty = &self.types[path];
            let name = path.rsplit("::").next().unwrap_or(path);
            types_by_name
                .entry(name.to_string())
                .or_default()
                .push(path.clone());
            let supers: HashSet<String> = ty
                .supers
                .iter()
                .map(|s| self.resolve_type(s, Some(path)))
                .collect();
            for parent in supers {
                if self.types.get(&parent).is_some_and(|t| t.is_protocol) {
                    conformers.entry(parent).or_default().push(path.clone());
                }
            }
            for (name, members) in &ty.members {
                if members.iter().any(|m| m.is_unit && m.params.is_some()) {
                    owners.entry(name.clone()).or_default().push(path.clone());
                }
            }
        }
        self.types_by_name = types_by_name;
        self.conformers = conformers;
        self.owners = owners;
    }

    /// The path of the type written `name` inside the type `scope`: nested in
    /// `scope` or one of its enclosing types, else top-level, else the only
    /// type of that name anywhere. A type from outside the project keeps the
    /// name as written.
    pub(super) fn resolve_type(
        &self,
        name: &str,
        scope: Option<&str>,
    ) -> String {
        if name == "Self"
            && let Some(scope) = scope
        {
            return scope.to_string();
        }
        for outer in enclosing_paths(scope) {
            let path = format!("{outer}::{name}");
            if self.types.contains_key(&path) {
                return path;
            }
        }
        if !self.types.contains_key(name)
            && let Some([only]) =
                self.types_by_name.get(name).map(Vec::as_slice)
        {
            return only.clone();
        }
        name.to_string()
    }

    /// Whether the project declares or extends the type.
    pub(super) fn has_type(&self, path: &str) -> bool {
        self.types.contains_key(path)
    }

    /// The type of a member, a property's or a call's result.
    pub(super) fn type_of(&self, member: &Member) -> Option<String> {
        let ty = member.ty.as_deref()?;
        Some(self.resolve_type(ty, member.owner.as_deref()))
    }

    /// The ids `path(...)` runs: the initializer, or the type itself when its
    /// initializer is synthesized. SwiftUI calls `body` on every view it is
    /// given, so constructing a type with a `body` counts as a call of it.
    pub(super) fn construct(
        &self,
        path: &str,
        args: &Args,
        from: &str,
    ) -> Vec<String> {
        let mut ids = self.unit_ids(path, "init", Some(args), from);
        let Some(ty) = self.types.get(path) else { return ids };
        if ids.is_empty() {
            let declared =
                ty.declared.iter().max_by_key(|(_, f)| closeness(f, from));
            ids.extend(declared.map(|(id, _)| id.clone()));
        }
        if let Some(body) = ty.members.get("body") {
            let body = closest(body.iter().filter(|m| m.is_unit), from);
            ids.extend(body.map(|m| m.id.clone()));
        }
        ids
    }

    /// The units that `name` on a value of type `path` can refer to. On a
    /// protocol, these are its extensions' and every conforming type's.
    pub(super) fn unit_ids(
        &self,
        path: &str,
        name: &str,
        args: Option<&Args>,
        from: &str,
    ) -> Vec<String> {
        let mut found: Vec<&Member> =
            self.member(path, name, args, from).into_iter().collect();
        for conformer in self.conformers.get(path).into_iter().flatten() {
            found.extend(self.own_member(conformer, name, args, from));
        }
        found.iter().filter(|m| m.is_unit).map(|m| m.id.clone()).collect()
    }

    /// The member `name` of the type `path` or the nearest of the types it
    /// inherits from.
    pub(super) fn member(
        &self,
        path: &str,
        name: &str,
        args: Option<&Args>,
        from: &str,
    ) -> Option<&Member> {
        let mut seen = HashSet::new();
        let mut queue = VecDeque::from([path.to_string()]);
        while let Some(path) = queue.pop_front() {
            if !seen.insert(path.clone()) {
                continue;
            }
            if let Some(member) = self.own_member(&path, name, args, from) {
                return Some(member);
            }
            for parent in self.supers(&path) {
                queue.push_back(parent);
            }
        }
        None
    }

    /// The types `path` inherits from or conforms to.
    pub(super) fn supers(&self, path: &str) -> Vec<String> {
        let supers = self.types.get(path).map_or(&[][..], |t| &t.supers);
        supers.iter().map(|s| self.resolve_type(s, Some(path))).collect()
    }

    fn own_member(
        &self,
        path: &str,
        name: &str,
        args: Option<&Args>,
        from: &str,
    ) -> Option<&Member> {
        pick(self.types.get(path)?.members.get(name)?, args, from)
    }

    /// The function or variable `name` outside any type, as seen from the
    /// unit `caller`: functions nested in it or around it come first.
    pub(super) fn global(
        &self,
        name: &str,
        args: Option<&Args>,
        from: &str,
        caller: &str,
    ) -> Option<&Member> {
        let members = self.globals.get(name)?;
        let nested = members.iter().filter(|m| {
            m.enclosing.as_deref().is_some_and(|e| is_within(caller, e))
        });
        let innermost = nested
            .filter(|m| matches(m, args))
            .max_by_key(|m| m.enclosing.as_ref().map(String::len));
        innermost.or_else(|| {
            let global = members.iter().filter(|m| m.enclosing.is_none());
            closest(global.filter(|m| matches(m, args)), from)
        })
    }

    /// The function `name` when only one type has one that accepts `args`,
    /// for receivers whose type is unknown. With `extensions_only`, only
    /// protocols and types from outside the project count: a receiver of an
    /// outside type can still have methods the project adds to those.
    /// Overrides don't count: their names belong to a superclass, often one
    /// of UIKit's, and are called on unrelated values.
    pub(super) fn only_method(
        &self,
        name: &str,
        args: &Args,
        extensions_only: bool,
        from: &str,
    ) -> Option<&Member> {
        let mut found = self
            .owners
            .get(name)?
            .iter()
            .filter(|path| {
                let ty = &self.types[*path];
                !extensions_only || ty.is_protocol || ty.declared.is_empty()
            })
            .filter_map(|path| self.own_member(path, name, Some(args), from))
            .filter(|m| m.is_unit && !m.is_override);
        let only = found.next()?;
        found.next().is_none().then_some(only)
    }
}

fn index_file(root: &Path, rel: &Path) -> Option<FileIndex> {
    let bytes = std::fs::read(root.join(rel)).ok()?;
    let src = String::from_utf8_lossy(&bytes);
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_swift::LANGUAGE.into()).ok()?;
    let tree = parser.parse(src.as_bytes(), None)?;
    let path = unit_path(rel);
    let mut index = FileIndex::default();
    for decl in decls::file_decls(tree.root_node(), &path, &src) {
        index.add(decl, &path);
    }
    Some(index)
}

impl FileIndex {
    fn add(&mut self, decl: Decl, file: &str) {
        match (decl.type_decl, decl.type_path) {
            (Some(ty), Some(path)) => {
                let declared = if ty.is_extension {
                    Vec::new()
                } else {
                    vec![(decl.id, file.to_string())]
                };
                let ty = Type {
                    declared,
                    is_protocol: ty.is_protocol,
                    supers: ty.supers,
                    members: HashMap::new(),
                };
                self.types.push((path, ty));
            }
            (_, owner) => self.members.push(Member {
                id: decl.id,
                file: file.to_string(),
                name: decl.name,
                params: decl.params,
                ty: decl.ty,
                owner,
                enclosing: decl.enclosing,
                is_override: decl.is_override,
                is_unit: matches!(
                    decl.unit,
                    Some(UnitKind::Function | UnitKind::Method)
                ),
            }),
        }
    }
}

/// `A::B::C`, `A::B`, `A`.
fn enclosing_paths(path: Option<&str>) -> impl Iterator<Item = &str> {
    std::iter::successors(path, |p| p.rsplit_once("::").map(|(o, _)| o))
}

fn is_within(id: &str, outer: &str) -> bool {
    id.strip_prefix(outer).is_some_and(|r| r.is_empty() || r.starts_with("::"))
}

/// The member a use with `args` refers to. A property matches any call: its
/// value may be a closure.
fn pick<'a>(
    members: &'a [Member],
    args: Option<&Args>,
    from: &str,
) -> Option<&'a Member> {
    closest(members.iter().filter(|m| matches(m, args)), from)
}

fn matches(member: &Member, args: Option<&Args>) -> bool {
    match (&member.params, args) {
        (Some(params), Some(args)) => accepts(params, args),
        _ => true,
    }
}

/// The member declared nearest to the file `from`, the first of equals.
fn closest<'a>(
    members: impl Iterator<Item = &'a Member>,
    from: &str,
) -> Option<&'a Member> {
    members.reduce(|best, m| {
        if closeness(&m.file, from) > closeness(&best.file, from) {
            m
        } else {
            best
        }
    })
}

/// How many leading path segments two files share; the most for one file.
fn closeness(a: &str, b: &str) -> usize {
    if a == b {
        return usize::MAX;
    }
    a.split('/').zip(b.split('/')).take_while(|(a, b)| a == b).count()
}

/// Whether a function with `params` can be called with `args`, by label.
fn accepts(params: &[Param], args: &Args) -> bool {
    if args.is_reference {
        return params.iter().map(|p| &p.label).eq(&args.labels);
    }
    let mut rest = params;
    let mut in_variadic = false;
    for label in &args.labels {
        if in_variadic && label == "_" {
            continue;
        }
        loop {
            let Some((param, tail)) = rest.split_first() else {
                return false;
            };
            rest = tail;
            in_variadic = param.variadic;
            if &param.label == label {
                break;
            }
            if !param.optional && !param.variadic {
                return false;
            }
        }
    }
    let required = rest.iter().filter(|p| !p.optional && !p.variadic).count();
    required <= args.trailing_closures && args.trailing_closures <= rest.len()
}
