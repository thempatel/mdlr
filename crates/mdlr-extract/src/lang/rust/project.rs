//! The crates of a project, their module trees and the names each module
//! defines or imports, so paths in function bodies can be resolved to unit
//! ids.
//!
//! Each target's module tree is walked from its root file by following
//! `mod x;` declarations (honoring `#[path]`) and inline `mod x { }` blocks.
//! A file reached from several crates (or twice in one crate through
//! `#[path]`) is a module in each. Item-level macro calls are expanded for
//! the names (and `mod x;` declarations) they produce: `cfg_if!` and the
//! project's own `macro_rules!` macros.

use super::cargo::{self, Target};
use super::cfg;
use super::macros::{self, MacroDef};
use super::syntax_util::{Import, type_path, use_imports};
use crate::syntax::text;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use tree_sitter::{Node, Tree};

pub(super) struct Module {
    pub krate: usize,
    pub parent: Option<usize>,
    /// The id prefix of this module's items, e.g. `regex::regex::bytes`.
    pub id_prefix: String,
    /// The module's path below its crate root, e.g. `regex::bytes`.
    rel_path: String,
    pub children: HashMap<String, usize>,
    fns: HashSet<String>,
    tuple_structs: HashSet<String>,
    types: HashMap<String, TypeDef>,
    imports: Vec<Import>,
}

enum TypeDef {
    /// A struct, enum or union.
    Adt,
    Trait,
    /// A type alias to a path type.
    Alias(Vec<String>),
    /// A type alias to anything else.
    Opaque,
}

/// What a path resolves to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Res {
    Module(usize),
    Adt(String),
    Trait(String),
    Fn(String),
    TupleStruct(String),
    /// An associated function: `Type::name` for a struct, enum or union, or
    /// `<trait's module>::name` for a trait method.
    Method(String),
    /// An enum variant.
    Variant {
        enum_id: String,
        name: String,
    },
    Other,
}

impl Res {
    /// The call id of an enum variant's constructor: its enum's module, then
    /// its name, like a tuple struct of that name in the same module.
    pub(super) fn variant_id(enum_id: &str, name: &str) -> String {
        let module = enum_id.rsplit_once("::").map_or(enum_id, |(m, _)| m);
        format!("{module}::{name}")
    }
}

/// A type as written in a signature or field, resolved when used.
#[derive(Debug, Clone)]
pub(super) enum TyRef {
    Path(Vec<String>),
    SelfTy,
    /// `Option<T>` or `Result<T, _>`: `T` after `?` or `.unwrap()`.
    Wrap(Box<TyRef>),
    /// `impl Trait` or `dyn Trait`.
    Bound(Vec<String>),
    /// A primitive, pointer or slice type, by [`prim_key`].
    Prim(String),
}

/// A type written in module `module`.
#[derive(Debug, Clone)]
struct Typed {
    module: usize,
    ty: TyRef,
}

/// A resolved type, as far as method calls need it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Ty {
    /// A struct, enum or union, by id.
    Adt(String),
    Wrap(Box<Ty>),
    /// Some type implementing these traits.
    Traits(Vec<String>),
    Prim(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Ns {
    Type,
    Value,
}

pub(super) struct Project {
    pub modules: Vec<Module>,
    /// File → the modules whose items it holds directly (one per crate that
    /// reaches it). Inline modules are reached through `children`.
    pub file_modules: HashMap<PathBuf, Vec<usize>>,
    crate_roots: Vec<usize>,
    /// Each crate's library name, if it is a library.
    crate_libs: Vec<Option<String>>,
    /// Library crate name → its root module.
    libs: HashMap<String, usize>,
    /// Per crate: renamed dependencies → their root module.
    renamed_deps: Vec<HashMap<String, usize>>,
    /// Struct/enum/union id → its methods, with their return types: those of
    /// inherent impls and of impls of the project's own traits. Impls of
    /// traits from outside the project (`Display`, `Iterator`, ...) are left
    /// out: a call can't be told apart from a call of the trait's method on
    /// some other type.
    methods: HashMap<String, HashMap<String, Option<Typed>>>,
    /// Free function id → its return type.
    fn_returns: HashMap<String, Typed>,
    /// Struct id → field name (`0`, `1`, ... for tuple structs) → type.
    fields: HashMap<String, HashMap<String, Typed>>,
    /// Enum id → variant → its fields.
    enums: HashMap<String, HashMap<String, HashMap<String, Typed>>>,
    /// Trait id → its method names.
    traits: HashMap<String, HashSet<String>>,
    /// Struct/enum/union id → the traits it implements.
    adt_traits: HashMap<String, Vec<String>>,
    /// [`prim_key`] → method name → ids of the functions in impls on such
    /// types.
    prim_methods: HashMap<String, HashMap<String, Vec<String>>>,
    /// `macro_rules!` macros by name.
    pub macros: HashMap<String, Vec<MacroDef>>,
}

/// A `mod x;` declaration waiting for its file to be parsed.
struct PendingFile {
    file: PathBuf,
    krate: usize,
    parent: Option<usize>,
    name: Option<String>,
    /// Whether the file's own `mod x;` children live next to it (crate roots,
    /// `mod.rs`, files loaded through `#[path]`) rather than in a directory
    /// named after it.
    mod_rs: bool,
}

/// Where a module's `mod x;` declarations find their files.
#[derive(Clone)]
struct Dirs {
    /// Directory for `x.rs` / `x/mod.rs`.
    children: PathBuf,
    /// Directory `#[path]` values are relative to.
    path_base: PathBuf,
}

/// An impl block seen while indexing, resolved once every module is known.
struct PendingImpl {
    module: usize,
    self_ty: Vec<String>,
    trait_path: Option<Vec<String>>,
    methods: Vec<(String, Option<TyRef>)>,
}

/// An item-level macro call, expanded once its macro is known.
struct PendingMacro {
    module: usize,
    name: String,
    args: String,
    dirs: Dirs,
}

/// What indexing a batch of items leaves to do.
#[derive(Default)]
struct Work {
    files: Vec<PendingFile>,
    impls: Vec<PendingImpl>,
    macros: Vec<PendingMacro>,
}

impl Project {
    pub(super) fn new(root: &Path, files: &[PathBuf]) -> Self {
        let file_set: HashSet<PathBuf> = files.iter().cloned().collect();
        let targets = cargo::targets(root, &file_set);
        let mut project = Project {
            modules: Vec::new(),
            file_modules: HashMap::new(),
            crate_roots: vec![usize::MAX; targets.len()],
            crate_libs: targets
                .iter()
                .map(|t| t.is_lib.then(|| t.name.clone()))
                .collect(),
            libs: HashMap::new(),
            renamed_deps: vec![HashMap::new(); targets.len()],
            methods: HashMap::new(),
            fn_returns: HashMap::new(),
            fields: HashMap::new(),
            enums: HashMap::new(),
            traits: HashMap::new(),
            adt_traits: HashMap::new(),
            prim_methods: HashMap::new(),
            macros: HashMap::new(),
        };
        let roots = targets.iter().enumerate().map(|(krate, t)| PendingFile {
            file: t.root.clone(),
            krate,
            parent: None,
            name: None,
            mod_rs: true,
        });
        let mut work = Work { files: roots.collect(), ..Work::default() };
        let mut impls = Vec::new();
        let mut seen: HashSet<(usize, PathBuf)> = HashSet::new();
        let mut parsed: HashMap<PathBuf, Option<(String, Tree)>> =
            HashMap::new();
        let mut deferred: Vec<PendingMacro> = Vec::new();
        loop {
            while !work.files.is_empty() {
                let mut pending = std::mem::take(&mut work.files);
                pending.retain(|p| {
                    file_set.contains(&p.file)
                        && seen.insert((p.krate, p.file.clone()))
                });
                let mut to_parse: Vec<&PathBuf> = pending
                    .iter()
                    .map(|p| &p.file)
                    .filter(|f| !parsed.contains_key(*f))
                    .collect();
                to_parse.sort();
                to_parse.dedup();
                let new: Vec<(PathBuf, Option<(String, Tree)>)> = to_parse
                    .par_iter()
                    .map(|f| ((*f).clone(), parse_file(&root.join(f))))
                    .collect();
                parsed.extend(new);
                for p in pending {
                    if let Some(Some((src, tree))) = parsed.get(&p.file) {
                        project.add_file_module(
                            &p,
                            &targets,
                            src,
                            tree.root_node(),
                            &mut work,
                        );
                    }
                }
                impls.append(&mut work.impls);
                deferred.append(&mut work.macros);
            }
            // Expand the item-level macro calls whose macro is now known.
            let before = deferred.len();
            let mut still = Vec::new();
            for call in std::mem::take(&mut deferred) {
                if !project.expand_item_macro(&call, &mut work) {
                    still.push(call);
                }
            }
            deferred = still;
            impls.append(&mut work.impls);
            deferred.append(&mut work.macros);
            if work.files.is_empty() && deferred.len() >= before {
                break;
            }
        }
        for (krate, target) in targets.iter().enumerate() {
            if target.is_lib && project.crate_roots[krate] != usize::MAX {
                project
                    .libs
                    .entry(target.name.clone())
                    .or_insert(project.crate_roots[krate]);
            }
        }
        for (krate, target) in targets.iter().enumerate() {
            for (alias, package) in &target.renamed_deps {
                let lib = targets
                    .iter()
                    .position(|t| t.is_lib && t.package == *package);
                if let Some(root) = lib
                    .map(|k| project.crate_roots[k])
                    .filter(|&r| r != usize::MAX)
                {
                    project.renamed_deps[krate].insert(alias.clone(), root);
                }
            }
        }
        for imp in impls {
            let Some(Res::Adt(id)) =
                project.resolve(imp.module, &imp.self_ty, Ns::Type)
            else {
                continue;
            };
            let trait_id = match &imp.trait_path {
                None => None,
                Some(path) => {
                    match project.resolve(imp.module, path, Ns::Type) {
                        Some(Res::Trait(t)) => Some(t),
                        _ => continue,
                    }
                }
            };
            let methods = project.methods.entry(id.clone()).or_default();
            for (name, ret) in imp.methods {
                methods.insert(
                    name,
                    ret.map(|ty| Typed { module: imp.module, ty }),
                );
            }
            if let Some(t) = trait_id {
                project.adt_traits.entry(id).or_default().push(t);
            }
        }
        project
    }

    fn add_file_module(
        &mut self,
        p: &PendingFile,
        targets: &[Target],
        src: &str,
        root: Node,
        work: &mut Work,
    ) {
        if !cfg::inner_attrs_active(root, src) {
            return;
        }
        let crate_prefix = crate_prefix(&p.file, &targets[p.krate].name);
        let rel_path = match (p.parent, &p.name) {
            (Some(parent), Some(name)) => {
                join_path(&self.modules[parent].rel_path, name)
            }
            _ => String::new(),
        };
        let id_prefix = join_path(&crate_prefix, &rel_path);
        let m = self.push_module(
            p.krate,
            p.parent,
            id_prefix,
            rel_path,
            p.name.as_deref(),
        );
        if p.parent.is_none() {
            self.crate_roots[p.krate] = m;
        }
        self.file_modules.entry(p.file.clone()).or_default().push(m);
        let dir = p.file.parent().unwrap_or(Path::new("")).to_path_buf();
        let children = if p.mod_rs {
            dir.clone()
        } else {
            dir.join(p.file.file_stem().unwrap_or_default())
        };
        let dirs = Dirs { children, path_base: dir };
        self.index_items(root, src, m, &dirs, work);
    }

    fn push_module(
        &mut self,
        krate: usize,
        parent: Option<usize>,
        id_prefix: String,
        rel_path: String,
        name: Option<&str>,
    ) -> usize {
        let m = self.modules.len();
        self.modules.push(Module {
            krate,
            parent,
            id_prefix,
            rel_path,
            children: HashMap::new(),
            fns: HashSet::new(),
            tuple_structs: HashSet::new(),
            types: HashMap::new(),
            imports: Vec::new(),
        });
        if let (Some(parent), Some(name)) = (parent, name) {
            self.modules[parent].children.insert(name.to_string(), m);
        }
        m
    }

    /// Expand an item-level macro call and index the items it produces.
    /// `false` when the macro is not known (yet) or no rule matches.
    fn expand_item_macro(
        &mut self,
        call: &PendingMacro,
        work: &mut Work,
    ) -> bool {
        let krate = self.modules[call.module].krate;
        let Some(defs) = self.macros.get(&call.name) else {
            return false;
        };
        let def =
            defs.iter().find(|d| d.krate == krate).or_else(|| defs.first());
        let Some(def) = def else { return false };
        let dollar_crate = self.dollar_crate(def.krate, krate);
        let args_src = format!("m!{}", call.args);
        let Some(args_tree) = super::parse(&args_src) else { return false };
        let Some(args) = find_kind(args_tree.root_node(), "token_tree") else {
            return false;
        };
        let Some(expansion) = def.expand(args, &args_src, &dollar_crate)
        else {
            return false;
        };
        let Some(tree) = super::parse(&expansion) else { return false };
        self.index_items(
            tree.root_node(),
            &expansion,
            call.module,
            &call.dirs,
            work,
        );
        true
    }

    /// What `$crate` becomes in a macro defined in `def_krate` and called in
    /// `call_krate`.
    pub(super) fn dollar_crate(
        &self,
        def_krate: usize,
        call_krate: usize,
    ) -> String {
        match &self.crate_libs[def_krate] {
            Some(lib) if def_krate != call_krate => format!("::{lib}"),
            _ => "crate".to_string(),
        }
    }

    /// Record the names defined and imported by the items in `container` (a
    /// file, an inline module body or a macro expansion).
    fn index_items(
        &mut self,
        container: Node,
        src: &str,
        m: usize,
        dirs: &Dirs,
        work: &mut Work,
    ) {
        for item in active_items(container, src) {
            let name = || {
                item.child_by_field_name("name")
                    .map(|n| text(n, src).to_string())
            };
            let id_of = |this: &Self, name: &str| {
                format!("{}::{name}", this.modules[m].id_prefix)
            };
            match item.kind() {
                "function_item" => {
                    let Some(name) = name() else { continue };
                    let ret = item
                        .child_by_field_name("return_type")
                        .and_then(|t| ty_ref(t, src));
                    if let Some(ty) = ret {
                        self.fn_returns.insert(
                            id_of(self, &name),
                            Typed { module: m, ty },
                        );
                    }
                    self.modules[m].fns.insert(name);
                }
                "struct_item" | "union_item" => {
                    let Some(name) = name() else { continue };
                    let body = item.child_by_field_name("body");
                    if body.is_some_and(|b| {
                        b.kind() == "ordered_field_declaration_list"
                    }) {
                        self.modules[m].tuple_structs.insert(name.clone());
                    }
                    if let Some(body) = body {
                        let fields = typed_fields(body, src, m);
                        self.fields.insert(id_of(self, &name), fields);
                    }
                    self.modules[m].types.insert(name, TypeDef::Adt);
                }
                "enum_item" => {
                    let Some(name) = name() else { continue };
                    let mut variants = HashMap::new();
                    if let Some(list) = item.child_by_field_name("body") {
                        for variant in active_items(list, src) {
                            let Some(vname) =
                                variant.child_by_field_name("name")
                            else {
                                continue;
                            };
                            let fields =
                                match variant.child_by_field_name("body") {
                                    Some(body) => typed_fields(body, src, m),
                                    None => HashMap::new(),
                                };
                            variants
                                .insert(text(vname, src).to_string(), fields);
                        }
                    }
                    self.enums.insert(id_of(self, &name), variants);
                    self.modules[m].types.insert(name, TypeDef::Adt);
                }
                "trait_item" => {
                    let Some(name) = name() else { continue };
                    let methods = item
                        .child_by_field_name("body")
                        .into_iter()
                        .flat_map(|body| active_items(body, src))
                        .filter(|f| {
                            matches!(
                                f.kind(),
                                "function_item" | "function_signature_item"
                            )
                        })
                        .filter_map(|f| f.child_by_field_name("name"))
                        .map(|n| text(n, src).to_string())
                        .collect();
                    self.traits.insert(id_of(self, &name), methods);
                    self.modules[m].types.insert(name, TypeDef::Trait);
                }
                "type_item" => {
                    let Some(name) = name() else { continue };
                    let target = item
                        .child_by_field_name("type")
                        .and_then(|t| type_path(t, src));
                    let def = match target {
                        Some(path) => TypeDef::Alias(path),
                        None => TypeDef::Opaque,
                    };
                    self.modules[m].types.insert(name, def);
                }
                "use_declaration" => {
                    self.modules[m].imports.extend(use_imports(item, src));
                }
                "extern_crate_declaration" => {
                    let Some(name) = name() else { continue };
                    let alias = item
                        .child_by_field_name("alias")
                        .map(|a| text(a, src).to_string())
                        .unwrap_or_else(|| name.clone());
                    self.modules[m].imports.push(Import {
                        name: Some(alias),
                        path: vec!["::".into(), name],
                    });
                }
                "impl_item" => self.index_impl(item, src, m, work),
                "mod_item" => self.index_mod(item, src, m, dirs, work),
                "macro_definition" => {
                    let Some(name) = name() else { continue };
                    let Some(def) = MacroDef::new(
                        text(item, src).to_string(),
                        self.modules[m].krate,
                    ) else {
                        continue;
                    };
                    self.macros.entry(name).or_default().push(def);
                }
                "macro_invocation" => {
                    self.index_macro_call(item, src, m, dirs, work)
                }
                "expression_statement" => {
                    if let Some(mac) = item
                        .named_child(0)
                        .filter(|c| c.kind() == "macro_invocation")
                    {
                        self.index_macro_call(mac, src, m, dirs, work);
                    }
                }
                _ => {}
            }
        }
    }

    /// An item-level macro call: the active branch of `cfg_if!` is indexed
    /// now, other calls once their macro is known.
    fn index_macro_call(
        &mut self,
        call: Node,
        src: &str,
        m: usize,
        dirs: &Dirs,
        work: &mut Work,
    ) {
        let Some(mac) = call.child_by_field_name("macro") else { return };
        let name =
            text(mac, src).rsplit("::").next().unwrap_or("").to_string();
        let Some(args) = find_kind(call, "token_tree") else { return };
        if name == "cfg_if" {
            if let Some(branch) = macros::cfg_if_branch(args, src)
                && let Some(tree) = super::parse(&branch)
            {
                self.index_items(tree.root_node(), &branch, m, dirs, work);
            }
            return;
        }
        work.macros.push(PendingMacro {
            module: m,
            name,
            args: text(args, src).to_string(),
            dirs: dirs.clone(),
        });
    }

    fn index_impl(
        &mut self,
        item: Node,
        src: &str,
        m: usize,
        work: &mut Work,
    ) {
        let methods: Vec<(String, Option<TyRef>)> = impl_fns(item, src)
            .filter_map(|f| {
                let name =
                    text(f.child_by_field_name("name")?, src).to_string();
                let ret = f
                    .child_by_field_name("return_type")
                    .and_then(|t| ty_ref(t, src));
                Some((name, ret))
            })
            .collect();
        match impl_self_path(item, src) {
            Some(self_ty) => {
                let trait_path = item
                    .child_by_field_name("trait")
                    .and_then(|t| type_path(t, src));
                work.impls.push(PendingImpl {
                    module: m,
                    self_ty,
                    trait_path,
                    methods,
                });
            }
            None => {
                let key = item
                    .child_by_field_name("type")
                    .and_then(|t| prim_key(t, src));
                let Some(key) = key else { return };
                let by_name = self.prim_methods.entry(key).or_default();
                for (name, _) in methods {
                    let id = format!("{}::{name}", self.modules[m].id_prefix);
                    let ids = by_name.entry(name).or_default();
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
        }
    }

    fn index_mod(
        &mut self,
        item: Node,
        src: &str,
        m: usize,
        dirs: &Dirs,
        work: &mut Work,
    ) {
        let Some(name) =
            item.child_by_field_name("name").map(|n| text(n, src).to_string())
        else {
            return;
        };
        let path_attr = path_attribute(item, src);
        let krate = self.modules[m].krate;
        if let Some(body) = item.child_by_field_name("body") {
            let parent = &self.modules[m];
            let prefix = format!("{}::{name}", parent.id_prefix);
            let rel_path = join_path(&parent.rel_path, &name);
            let child = self.push_module(
                krate,
                Some(m),
                prefix,
                rel_path,
                Some(&name),
            );
            let sub = dirs
                .children
                .join(path_attr.as_deref().unwrap_or(file_name(&name)));
            let child_dirs = Dirs { children: sub.clone(), path_base: sub };
            self.index_items(body, src, child, &child_dirs, work);
            return;
        }
        let pending = |file: PathBuf, mod_rs: bool| PendingFile {
            file: cargo::normalize(&file),
            krate,
            parent: Some(m),
            name: Some(name.clone()),
            mod_rs,
        };
        match path_attr {
            Some(path) => {
                work.files.push(pending(dirs.path_base.join(path), true))
            }
            None => {
                let stem = file_name(&name);
                work.files.push(pending(
                    dirs.children.join(format!("{stem}.rs")),
                    false,
                ));
                work.files.push(pending(
                    dirs.children.join(stem).join("mod.rs"),
                    true,
                ));
            }
        }
    }

    pub(super) fn crate_root(&self, m: usize) -> usize {
        self.crate_roots[self.modules[m].krate]
    }

    /// Whether the struct/enum/union `adt` has a method `name` in some impl.
    pub(super) fn has_method(&self, adt: &str, name: &str) -> bool {
        self.methods.get(adt).is_some_and(|m| m.contains_key(name))
    }

    /// The call id of method `name` on a value of type `ty`: the impl's
    /// method, or for a trait-typed value (or a struct/enum whose own impls
    /// lack the method) the trait method, named `<trait's module>::name` like
    /// a free function there.
    pub(super) fn method_id(&self, ty: &Ty, name: &str) -> Option<String> {
        let trait_method = |traits: &[String]| {
            traits
                .iter()
                .find(|t| {
                    self.traits.get(*t).is_some_and(|ms| ms.contains(name))
                })
                .map(|t| {
                    let module =
                        t.rsplit_once("::").map_or(t.as_str(), |(m, _)| m);
                    format!("{module}::{name}")
                })
        };
        match ty {
            Ty::Adt(adt) if self.has_method(adt, name) => {
                Some(format!("{adt}::{name}"))
            }
            Ty::Adt(adt) => trait_method(self.adt_traits.get(adt)?),
            Ty::Traits(traits) => trait_method(traits),
            Ty::Prim(key) => {
                let ids = self.prim_methods.get(key)?.get(name)?;
                (ids.len() == 1).then(|| ids[0].clone())
            }
            Ty::Wrap(_) => None,
        }
    }

    /// The return type of method `name` of `adt`.
    pub(super) fn method_return(&self, adt: &str, name: &str) -> Option<Ty> {
        let ret = self.methods.get(adt)?.get(name)?.as_ref()?;
        self.resolve_ty(ret.module, &ret.ty, Some(adt))
    }

    /// The return type of the free function `id`.
    pub(super) fn fn_return(&self, id: &str) -> Option<Ty> {
        let ret = self.fn_returns.get(id)?;
        self.resolve_ty(ret.module, &ret.ty, None)
    }

    /// The type of field `field` of struct `adt`, or the unresolved type when
    /// it names something else (such as a type parameter).
    pub(super) fn field_type(&self, adt: &str, field: &str) -> Option<Ty> {
        let typed = self.fields.get(adt)?.get(field)?;
        self.resolve_ty(typed.module, &typed.ty, Some(adt))
    }

    /// The written type of field `field` of struct `adt`.
    pub(super) fn field_ty_ref(
        &self,
        adt: &str,
        field: &str,
    ) -> Option<&TyRef> {
        self.fields.get(adt)?.get(field).map(|t| &t.ty)
    }

    /// The type of field `field` (a name, or a position for tuple variants)
    /// of a variant.
    pub(super) fn variant_field(
        &self,
        enum_id: &str,
        variant: &str,
        field: &str,
    ) -> Option<Ty> {
        let typed = self.enums.get(enum_id)?.get(variant)?.get(field)?;
        self.resolve_ty(typed.module, &typed.ty, Some(enum_id))
    }

    /// Resolve a type written in module `m`, where `Self` is `self_adt`.
    pub(super) fn resolve_ty(
        &self,
        m: usize,
        ty: &TyRef,
        self_adt: Option<&str>,
    ) -> Option<Ty> {
        match ty {
            TyRef::Path(segs) => match self.resolve(m, segs, Ns::Type)? {
                Res::Adt(id) => Some(Ty::Adt(id)),
                Res::Trait(id) => Some(Ty::Traits(vec![id])),
                _ => None,
            },
            TyRef::SelfTy => self_adt.map(|a| Ty::Adt(a.to_string())),
            TyRef::Wrap(inner) => {
                Some(Ty::Wrap(Box::new(self.resolve_ty(m, inner, self_adt)?)))
            }
            TyRef::Bound(segs) => match self.resolve(m, segs, Ns::Type)? {
                Res::Trait(id) => Some(Ty::Traits(vec![id])),
                _ => None,
            },
            TyRef::Prim(key) => Some(Ty::Prim(key.clone())),
        }
    }

    /// Resolve `segs` as written in module `m`. `ns` is the namespace of the
    /// last segment; earlier segments are looked up as modules or types.
    pub(super) fn resolve(
        &self,
        m: usize,
        segs: &[String],
        ns: Ns,
    ) -> Option<Res> {
        let mut stack = Vec::new();
        self.resolve_in(m, segs, ns, &mut stack)
    }

    /// Resolve the segments after the first, which resolved to `cur`.
    pub(super) fn resolve_rest(
        &self,
        cur: Res,
        rest: &[String],
        ns: Ns,
    ) -> Option<Res> {
        let mut stack = Vec::new();
        self.walk_segments(cur, rest, ns, &mut stack)
    }

    fn resolve_in(
        &self,
        m: usize,
        segs: &[String],
        ns: Ns,
        stack: &mut Vec<(usize, String, Ns)>,
    ) -> Option<Res> {
        if stack.len() > 24 {
            return None;
        }
        let (first, mut rest) = segs.split_first()?;
        let cur = match first.as_str() {
            "crate" | "$crate" => Res::Module(self.crate_root(m)),
            "self" => Res::Module(m),
            "super" => Res::Module(self.modules[m].parent?),
            "::" => {
                let (name, tail) = rest.split_first()?;
                rest = tail;
                Res::Module(self.extern_crate(m, name)?)
            }
            name => {
                let first_ns = if rest.is_empty() { ns } else { Ns::Type };
                self.lookup_scope(m, name, first_ns, stack)?
            }
        };
        self.walk_segments(cur, rest, ns, stack)
    }

    fn walk_segments(
        &self,
        mut cur: Res,
        rest: &[String],
        ns: Ns,
        stack: &mut Vec<(usize, String, Ns)>,
    ) -> Option<Res> {
        for (i, seg) in rest.iter().enumerate() {
            let last = i + 1 == rest.len();
            cur = match cur {
                Res::Module(k) => match seg.as_str() {
                    "super" => Res::Module(self.modules[k].parent?),
                    "self" => Res::Module(k),
                    _ => self.lookup_in_module(
                        k,
                        seg,
                        if last { ns } else { Ns::Type },
                        stack,
                    )?,
                },
                Res::Adt(id) if last => self.assoc(&id, seg),
                Res::Trait(id) if last => {
                    let has = self
                        .traits
                        .get(&id)
                        .is_some_and(|ms| ms.contains(seg));
                    let module =
                        id.rsplit_once("::").map_or(id.as_str(), |(m, _)| m);
                    if !has {
                        return None;
                    }
                    Res::Method(format!("{module}::{seg}"))
                }
                _ => return None,
            };
        }
        Some(cur)
    }

    /// `Adt::name`: an associated function, a variant of an enum, or the
    /// method of a project trait the type implements.
    pub(super) fn assoc(&self, adt: &str, name: &str) -> Res {
        if self.enums.get(adt).is_some_and(|vs| vs.contains_key(name))
            && !self.has_method(adt, name)
        {
            return Res::Variant {
                enum_id: adt.to_string(),
                name: name.to_string(),
            };
        }
        match self.method_id(&Ty::Adt(adt.to_string()), name) {
            Some(id) => Res::Method(id),
            None => Res::Other,
        }
    }

    /// A name used in module `m`: its items and imports, then other crates.
    fn lookup_scope(
        &self,
        m: usize,
        name: &str,
        ns: Ns,
        stack: &mut Vec<(usize, String, Ns)>,
    ) -> Option<Res> {
        if let Some(res) = self.lookup_in_module(m, name, ns, stack) {
            return Some(res);
        }
        match ns {
            Ns::Type => self.extern_crate(m, name).map(Res::Module),
            Ns::Value => None,
        }
    }

    /// The root module of the library crate that module `m` names `name`.
    fn extern_crate(&self, m: usize, name: &str) -> Option<usize> {
        let renamed = self.renamed_deps[self.modules[m].krate].get(name);
        renamed.or_else(|| self.libs.get(name)).copied()
    }

    fn lookup_in_module(
        &self,
        k: usize,
        name: &str,
        ns: Ns,
        stack: &mut Vec<(usize, String, Ns)>,
    ) -> Option<Res> {
        if stack.iter().any(|(m, n, s)| *m == k && n == name && *s == ns) {
            return None;
        }
        let module = &self.modules[k];
        let id = || format!("{}::{name}", module.id_prefix);
        match ns {
            Ns::Type => {
                if let Some(&child) = module.children.get(name) {
                    return Some(Res::Module(child));
                }
                match module.types.get(name) {
                    Some(TypeDef::Adt) => return Some(Res::Adt(id())),
                    Some(TypeDef::Trait) => return Some(Res::Trait(id())),
                    Some(TypeDef::Opaque) => return Some(Res::Other),
                    Some(TypeDef::Alias(path)) => {
                        stack.push((k, name.to_string(), ns));
                        let res = self.resolve_in(k, path, Ns::Type, stack);
                        stack.pop();
                        return Some(res.unwrap_or(Res::Other));
                    }
                    None => {}
                }
            }
            Ns::Value => {
                if module.fns.contains(name) {
                    return Some(Res::Fn(id()));
                }
                if module.tuple_structs.contains(name) {
                    return Some(Res::TupleStruct(id()));
                }
            }
        }
        stack.push((k, name.to_string(), ns));
        let res = self.lookup_imports(k, name, ns, stack);
        stack.pop();
        res
    }

    fn lookup_imports(
        &self,
        k: usize,
        name: &str,
        ns: Ns,
        stack: &mut Vec<(usize, String, Ns)>,
    ) -> Option<Res> {
        let module = &self.modules[k];
        for import in &module.imports {
            if import.name.as_deref() == Some(name)
                && let Some(res) = self.resolve_in(k, &import.path, ns, stack)
            {
                return Some(res);
            }
        }
        for import in &module.imports {
            if import.name.is_some() {
                continue;
            }
            match self.resolve_in(k, &import.path, Ns::Type, stack) {
                Some(Res::Module(target)) if target != k => {
                    if let Some(res) =
                        self.lookup_in_module(target, name, ns, stack)
                    {
                        return Some(res);
                    }
                }
                Some(Res::Adt(enum_id))
                    if self
                        .enums
                        .get(&enum_id)
                        .is_some_and(|v| v.contains_key(name)) =>
                {
                    return Some(Res::Variant {
                        enum_id,
                        name: name.to_string(),
                    });
                }
                _ => {}
            }
        }
        None
    }
}

/// Parse a file from disk.
fn parse_file(path: &Path) -> Option<(String, Tree)> {
    let bytes = std::fs::read(path).ok()?;
    let src = String::from_utf8_lossy(&bytes).into_owned();
    let tree = super::parse(&src)?;
    Some((src, tree))
}

/// The first descendant of `node` (itself included) of kind `kind`.
pub(super) fn find_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    if node.kind() == kind {
        return Some(node);
    }
    let mut cursor = node.walk();
    let children: Vec<Node<'a>> = node.named_children(&mut cursor).collect();
    children.into_iter().find_map(|c| find_kind(c, kind))
}

/// A module name as a file name: `r#match` lives in `match.rs`.
fn file_name(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

/// A type node as a [`TyRef`]: references and `Box`/`Rc`/`Arc` are seen
/// through (method calls auto-deref), `Option`/`Result` wrap their first
/// argument.
pub(super) fn ty_ref(node: Node, src: &str) -> Option<TyRef> {
    match node.kind() {
        "reference_type" => {
            let inner = node.child_by_field_name("type")?;
            prim_key(node, src).map(TyRef::Prim).or_else(|| ty_ref(inner, src))
        }
        "type_identifier" if text(node, src) == "Self" => Some(TyRef::SelfTy),
        "type_identifier" | "scoped_type_identifier" => {
            type_path(node, src).map(TyRef::Path)
        }
        "generic_type" => {
            let path = type_path(node, src)?;
            let last = path.last()?.as_str();
            let first_arg = || {
                let args = node.child_by_field_name("type_arguments")?;
                let mut cursor = args.walk();
                let arg = args
                    .named_children(&mut cursor)
                    .find(|a| a.kind() != "lifetime");
                arg.and_then(|a| ty_ref(a, src))
            };
            match last {
                "Option" | "Result" => {
                    Some(TyRef::Wrap(Box::new(first_arg()?)))
                }
                _ if last.ends_with("Result") => {
                    Some(TyRef::Wrap(Box::new(first_arg()?)))
                }
                "Box" | "Rc" | "Arc" => first_arg(),
                _ => Some(TyRef::Path(path)),
            }
        }
        "abstract_type" | "dynamic_type" => {
            let bound = node.child_by_field_name("trait")?;
            type_path(bound, src).map(TyRef::Bound)
        }
        _ => prim_key(node, src).map(TyRef::Prim),
    }
}

/// A key for types that are not structs, enums or unions, so methods of
/// impls on them can be found by receiver type: the primitive's name, `*`
/// for raw pointers, `[]` for slices and arrays. References are looked
/// through.
pub(super) fn prim_key(node: Node, src: &str) -> Option<String> {
    match node.kind() {
        "primitive_type" => Some(text(node, src).to_string()),
        "pointer_type" => Some("*".to_string()),
        "array_type" => Some("[]".to_string()),
        "reference_type" => prim_key(node.child_by_field_name("type")?, src),
        _ => None,
    }
}

/// The fields of a struct or variant body with a usable type.
fn typed_fields(body: Node, src: &str, m: usize) -> HashMap<String, Typed> {
    let mut out = HashMap::new();
    let mut cursor = body.walk();
    let mut index = 0;
    for child in body.named_children(&mut cursor) {
        match child.kind() {
            "field_declaration" => {
                let name = child
                    .child_by_field_name("name")
                    .map(|n| text(n, src).to_string());
                let ty = child
                    .child_by_field_name("type")
                    .and_then(|t| ty_ref(t, src));
                if let (Some(name), Some(ty)) = (name, ty) {
                    out.insert(name, Typed { module: m, ty });
                }
            }
            "visibility_modifier"
            | "attribute_item"
            | "line_comment"
            | "block_comment" => {}
            _ if body.kind() == "ordered_field_declaration_list" => {
                if let Some(ty) = ty_ref(child, src) {
                    out.insert(index.to_string(), Typed { module: m, ty });
                }
                index += 1;
            }
            _ => {}
        }
    }
    out
}

fn join_path(prefix: &str, name: &str) -> String {
    match (prefix.is_empty(), name.is_empty()) {
        (_, true) => prefix.to_string(),
        (true, false) => name.to_string(),
        (false, false) => format!("{prefix}::{name}"),
    }
}

/// The id prefix of a crate's items in `file`. A test, example or bench
/// target `<package>/tests/<name>.rs` is named after its file, so the same
/// name recurs across packages; its ids are qualified as
/// `<package>::tests::<name>`.
fn crate_prefix(file: &Path, crate_name: &str) -> String {
    let parts: Vec<&str> = file.iter().filter_map(|p| p.to_str()).collect();
    let n = parts.len();
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if n >= 3
        && matches!(parts[n - 2], "tests" | "benches" | "examples")
        && stem == crate_name
    {
        return format!(
            "{}::{}::{crate_name}",
            parts[n - 3].replace('-', "_"),
            parts[n - 2]
        );
    }
    crate_name.to_string()
}

/// The items of a file or module body whose `#[cfg]` holds.
pub(super) fn active_items<'a>(
    container: Node<'a>,
    src: &'a str,
) -> impl Iterator<Item = Node<'a>> + 'a {
    let mut cursor = container.walk();
    let items: Vec<Node<'a>> = container.named_children(&mut cursor).collect();
    let flags = cfg::active_flags(&items, src);
    items
        .into_iter()
        .zip(flags)
        .filter(|(_, active)| *active)
        .map(|(item, _)| item)
}

/// The functions with a body in an impl block, `#[cfg]` permitting.
pub(super) fn impl_fns<'a>(
    impl_item: Node<'a>,
    src: &'a str,
) -> impl Iterator<Item = Node<'a>> + 'a {
    impl_item
        .child_by_field_name("body")
        .into_iter()
        .flat_map(move |body| active_items(body, src))
        .filter(|f| {
            f.kind() == "function_item"
                && f.child_by_field_name("body").is_some()
        })
}

/// The path of an impl block's self type, when it is a (possibly generic)
/// path type that is not one of the impl's own type parameters.
pub(super) fn impl_self_path(
    impl_item: Node,
    src: &str,
) -> Option<Vec<String>> {
    let ty = impl_item.child_by_field_name("type")?;
    if !matches!(
        ty.kind(),
        "type_identifier" | "scoped_type_identifier" | "generic_type"
    ) {
        return None;
    }
    let path = type_path(ty, src)?;
    if let [single] = path.as_slice()
        && type_params(impl_item, src).iter().any(|p| p == single)
    {
        return None;
    }
    Some(path)
}

/// The names of an item's type parameters.
pub(super) fn type_params(item: Node, src: &str) -> Vec<String> {
    let Some(params) = item.child_by_field_name("type_parameters") else {
        return Vec::new();
    };
    let mut cursor = params.walk();
    params
        .named_children(&mut cursor)
        .filter(|p| p.kind() == "type_parameter")
        .filter_map(|p| p.child_by_field_name("name"))
        .map(|n| text(n, src).to_string())
        .collect()
}

/// The value of a `#[path = "..."]` attribute on an item, including one
/// inside a `#[cfg_attr(..)]` whose predicate holds.
fn path_attribute(item: Node, src: &str) -> Option<String> {
    let mut prev = item.prev_sibling();
    while let Some(node) = prev {
        match node.kind() {
            "attribute_item" => {
                let attr = node.named_child(0)?;
                let name = attr.named_child(0).map(|n| text(n, src));
                if name == Some("path")
                    && let Some(value) = attr.child_by_field_name("value")
                {
                    return Some(
                        text(value, src).trim_matches('"').to_string(),
                    );
                }
                if name == Some("cfg_attr")
                    && let Some(path) = cfg_attr_path(attr, src)
                {
                    return Some(path);
                }
            }
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        prev = node.prev_sibling();
    }
    None
}

/// `cfg_attr(pred, path = "x")` → `x` when `pred` holds.
fn cfg_attr_path(attr: Node, src: &str) -> Option<String> {
    let args = attr.child_by_field_name("arguments")?;
    let inner = macros::inner_text(args, src);
    let (pred, rest) = inner.split_once(',')?;
    let rest = rest.trim();
    let value =
        rest.strip_prefix("path")?.trim_start().strip_prefix('=')?.trim();
    let pred_src = format!("#[cfg({})] fn x() {{}}", pred.trim());
    let tree = super::parse(&pred_src)?;
    let func = tree.root_node().named_child(1)?;
    cfg::is_active(func, &pred_src)
        .then(|| value.trim_matches('"').to_string())
}
