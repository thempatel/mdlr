use mdlr_core::{Unit, UnitKind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Write `files` (path, contents) into a fresh directory and extract it.
fn extract(files: &[(&str, &str)]) -> Vec<Unit> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir()
        .join(format!("mdlr-extract-rust-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut rels = Vec::new();
    for (path, contents) in files {
        let full = root.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, contents).unwrap();
        rels.push(PathBuf::from(path));
    }
    let units = mdlr_extract::extract(&root, &rels)
        .into_iter()
        .flat_map(|f| f.units)
        .collect();
    std::fs::remove_dir_all(&root).unwrap();
    units
}

const MANIFEST: &str = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n";

/// Extract a one-file library crate `demo`.
fn lib(src: &str) -> Vec<Unit> {
    extract(&[("Cargo.toml", MANIFEST), ("src/lib.rs", src)])
}

fn unit<'a>(units: &'a [Unit], id: &str) -> &'a Unit {
    units.iter().find(|u| u.id == id).unwrap_or_else(|| {
        let ids: Vec<&str> = units.iter().map(|u| u.id.as_str()).collect();
        panic!("no unit {id} in {ids:?}")
    })
}

fn ids(units: &[Unit]) -> Vec<&str> {
    let mut ids: Vec<&str> = units.iter().map(|u| u.id.as_str()).collect();
    ids.sort();
    ids
}

fn calls<'a>(units: &'a [Unit], id: &str) -> Vec<&'a str> {
    unit(units, id).calls.iter().map(String::as_str).collect()
}

fn cognitive(body: &str) -> usize {
    let units =
        lib(&format!("fn f(a: bool, b: bool, xs: Vec<u8>) {{ {body} }}"));
    unit(&units, "demo::f").cognitive_complexity
}

#[test]
fn ids_follow_the_module_tree() {
    let units = extract(&[
        ("Cargo.toml", MANIFEST),
        (
            "src/lib.rs",
            "mod a;\nmod b;\nfn top() {}\nmod inline { fn f() {} }\n",
        ),
        ("src/a.rs", "mod nested;\npub fn fa() {}\n"),
        ("src/a/nested.rs", "pub fn fn_nested() {}\n"),
        ("src/b/mod.rs", "pub fn fb() {}\n"),
        ("src/unreached.rs", "pub fn lost() {}\n"),
    ]);
    assert_eq!(
        ids(&units),
        [
            "demo::a::fa",
            "demo::a::nested::fn_nested",
            "demo::b::fb",
            "demo::inline::f",
            "demo::top"
        ]
    );
}

#[test]
fn path_attribute_and_raw_identifiers() {
    let units = extract(&[
        ("Cargo.toml", MANIFEST),
        (
            "src/lib.rs",
            "#[path = \"other/impl.rs\"]\nmod imp;\nmod r#match;\n",
        ),
        ("src/other/impl.rs", "pub fn f() {}\n"),
        ("src/match.rs", "pub fn g() {}\n"),
    ]);
    assert_eq!(ids(&units), ["demo::imp::f", "demo::r#match::g"]);
}

#[test]
fn crate_names_come_from_targets() {
    let units = extract(&[
        ("Cargo.toml", "[package]\nname = \"my-tool\"\nversion = \"0.1.0\"\n"),
        ("src/lib.rs", "pub fn lib_fn() {}\n"),
        ("src/main.rs", "fn main() {}\n"),
        ("build.rs", "fn main() {}\n"),
        ("tests/smoke.rs", "fn check() {}\n"),
    ]);
    assert_eq!(
        ids(&units),
        [
            "build_script_build::main",
            "my_tool::lib_fn",
            "my_tool::main",
            "smoke::check"
        ]
    );
}

#[test]
fn member_test_targets_are_qualified_by_package() {
    let units = extract(&[
        ("Cargo.toml", "[workspace]\nmembers = [\"my-tool\"]\n"),
        (
            "my-tool/Cargo.toml",
            "[package]\nname = \"my-tool\"\nversion = \"0.1.0\"\n",
        ),
        ("my-tool/src/lib.rs", "pub fn lib_fn() {}\n"),
        ("my-tool/tests/smoke.rs", "fn check() { my_tool::lib_fn() }\n"),
    ]);
    assert_eq!(
        ids(&units),
        ["my_tool::lib_fn", "my_tool::tests::smoke::check"]
    );
    assert_eq!(
        calls(&units, "my_tool::tests::smoke::check"),
        ["my_tool::lib_fn"]
    );
}

#[test]
fn workspace_members() {
    let units = extract(&[
        ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
        (
            "crates/one/Cargo.toml",
            "[package]\nname = \"one\"\nversion = \"0.1.0\"\n",
        ),
        ("crates/one/src/lib.rs", "pub fn f() {}\n"),
        (
            "crates/two/Cargo.toml",
            "[package]\nname = \"two\"\nversion = \"0.1.0\"\n",
        ),
        ("crates/two/src/lib.rs", "pub fn g() { one::f() }\n"),
    ]);
    assert_eq!(calls(&units, "two::g"), ["one::f"]);
}

#[test]
fn units_kinds_and_parents() {
    let units = lib("
        pub struct S { x: u32 }
        pub enum E { A }
        pub trait T { fn provided(&self) {} }
        impl S { pub fn new() -> Self { S { x: 0 } } }
        impl T for E {}
        impl T for u32 { fn provided(&self) {} }
        fn outer() { fn inner() {} }
    ");
    assert_eq!(
        ids(&units),
        ["demo::S", "demo::S::new", "demo::outer", "demo::provided"]
    );
    assert_eq!(unit(&units, "demo::S").kind, UnitKind::Struct);
    let new = unit(&units, "demo::S::new");
    assert_eq!(new.kind, UnitKind::Method);
    assert_eq!(new.parent.as_deref(), Some("demo::S"));
    assert_eq!(unit(&units, "demo::provided").kind, UnitKind::Function);
}

#[test]
fn cfg_test_and_other_platforms_are_left_out_and_features_are_on() {
    let units = lib("
        pub fn kept() {}
        #[cfg(test)]
        mod tests { fn t() {} }
        #[cfg(test)]
        fn test_only() {}
        #[cfg(target_os = \"no-such-os\")]
        fn elsewhere() {}
        #[cfg(feature = \"extra\")]
        fn featured() {}
        #[cfg(not(feature = \"extra\"))]
        fn featureless() {}
    ");
    assert_eq!(ids(&units), ["demo::featured", "demo::kept"]);
}

#[test]
fn spans_include_attributes_and_attached_comments() {
    let units =
        lib("// not attached\n\n/// Doc.\n#[inline]\npub fn f() {\n}\n");
    let f = unit(&units, "demo::f");
    assert_eq!((f.span.start_line, f.span.end_line), (3, 6));
}

#[test]
fn calls_through_paths_and_imports() {
    let units = lib("
        mod util { pub fn helper() {} pub fn other() {} }
        use util::helper;
        pub fn f() {
            helper();
            util::other();
            crate::util::helper();
        }
    ");
    assert_eq!(
        calls(&units, "demo::f"),
        ["demo::util::helper", "demo::util::other"]
    );
}

#[test]
fn calls_of_associated_functions_and_methods() {
    let units = lib("
        pub struct S;
        impl S {
            pub fn new() -> S { S }
            fn step(&self) -> &S { self }
            fn run(&self) { self.step().step(); Self::new(); }
        }
        pub fn f(s: &S) { let t = S::new(); t.run(); s.step(); }
    ");
    assert_eq!(
        calls(&units, "demo::S::run"),
        ["demo::S::step", "demo::S::new"]
    );
    assert_eq!(
        calls(&units, "demo::f"),
        ["demo::S::new", "demo::S::run", "demo::S::step"]
    );
}

#[test]
fn calls_through_fields_and_return_types() {
    let units = lib("
        pub struct Inner;
        impl Inner { fn go(&self) {} }
        pub struct Outer { inner: Inner }
        impl Outer { fn inner(&self) -> Option<&Inner> { Some(&self.inner) } }
        pub fn f(o: Outer) { o.inner.go(); o.inner().unwrap().go(); }
    ");
    assert_eq!(
        calls(&units, "demo::f"),
        ["demo::Inner::go", "demo::Outer::inner"]
    );
}

#[test]
fn trait_methods_on_generic_receivers() {
    let units = lib("
        pub mod de { pub trait Visit { fn visit(&self); } }
        use de::Visit;
        pub fn f<V: Visit>(v: V) { v.visit(); }
        pub fn g(v: &dyn Visit) { v.visit(); }
        pub fn h<V>(v: V) where V: Visit { V::visit(&v); }
    ");
    assert_eq!(calls(&units, "demo::f"), ["demo::de::visit"]);
    assert_eq!(calls(&units, "demo::g"), ["demo::de::visit"]);
    assert_eq!(calls(&units, "demo::h"), ["demo::de::visit"]);
}

#[test]
fn variant_payloads_are_typed() {
    let units = lib("
        pub struct S;
        impl S { fn go(&self) {} }
        pub enum E { One(S), Two { s: S } }
        pub fn f(e: E) {
            match e { E::One(s) => s.go(), E::Two { s } => s.go() }
        }
    ");
    assert_eq!(calls(&units, "demo::f"), ["demo::S::go"]);
}

#[test]
fn constructors_are_calls() {
    let units = lib("
        pub struct Wrap(u8);
        pub enum E { Wrap(u8) }
        pub fn f() -> Wrap { Wrap(1) }
        pub fn g() -> E { E::Wrap(1) }
    ");
    assert_eq!(calls(&units, "demo::f"), ["demo::Wrap"]);
    assert_eq!(calls(&units, "demo::g"), ["demo::Wrap"]);
}

#[test]
fn functions_used_as_values() {
    let units = lib("
        fn double(x: u8) -> u8 { x * 2 }
        pub fn f(xs: Vec<u8>) -> Vec<u8> { xs.into_iter().map(double).collect() }
    ");
    assert_eq!(calls(&units, "demo::f"), ["demo::double"]);
}

#[test]
fn local_bindings_shadow_functions() {
    let units = lib("
        fn helper() {}
        pub fn f() { let helper = || {}; helper(); }
    ");
    assert!(calls(&units, "demo::f").is_empty());
}

#[test]
fn unexpanded_macro_arguments_are_searched_for_functions() {
    let units = lib("
        pub struct S;
        impl S { fn name(&self) -> u8 { 0 } }
        fn helper() -> u8 { 1 }
        pub fn f(s: S) { println!(\"{} {}\", helper(), s.name()); }
    ");
    assert_eq!(calls(&units, "demo::f"), ["demo::helper"]);
}

#[test]
fn project_macros_are_expanded() {
    let units = lib("
        pub struct One;
        impl One { fn new() -> One { One } fn find(&self, x: u8) {} }
        macro_rules! run {
            ($ty:ident, $method:ident, $($arg:expr),+) => {{ $ty::new().$method($($arg),+) }};
        }
        pub fn f() { run!(One, find, 1) }
    ");
    assert_eq!(
        calls(&units, "demo::f"),
        ["demo::One::find", "demo::One::new"]
    );
}

#[test]
fn macros_declare_modules() {
    let units = extract(&[
        ("Cargo.toml", MANIFEST),
        (
            "src/lib.rs",
            "macro_rules! root { () => { // comment\n mod a; }; }\nroot!();\ncfg_if::cfg_if! { if #[cfg(test)] { mod b; } else { mod c; } }\n",
        ),
        ("src/a.rs", "pub fn fa() {}\n"),
        ("src/b.rs", "pub fn fb() {}\n"),
        ("src/c.rs", "pub fn fc() {}\n"),
    ]);
    assert_eq!(ids(&units), ["demo::a::fa", "demo::c::fc"]);
}

#[test]
fn cognitive_complexity() {
    assert_eq!(cognitive("if a { }"), 1);
    assert_eq!(cognitive("if a { if b { } }"), 3);
    assert_eq!(cognitive("if a { } else if b { } else { }"), 3);
    assert_eq!(cognitive("for x in xs { while a { } }"), 3);
    assert_eq!(cognitive("let _ = a && b || a;"), 2);
    assert_eq!(cognitive("match a { true => if b { }, false => {} }"), 3);
    assert_eq!(cognitive("let c = || if a { }; c();"), 2);
    assert_eq!(cognitive("println!(\"{}\", if a { 1 } else { 2 });"), 0);
}

#[test]
fn macros_defined_by_macros() {
    let units = lib("
        macro_rules! root {
            () => {
                macro_rules! tri {
                    ($expr:expr) => { match $expr { Ok(v) => v, Err(e) => return Err(e) } };
                }
            };
        }
        root!();
        pub trait Access { fn next(&mut self) -> Result<u8, ()>; }
        pub fn f<A: Access>(mut a: A) -> Result<u8, ()> { Ok(tri!(a.next())) }
    ");
    assert_eq!(calls(&units, "demo::f"), ["demo::next"]);
}

#[test]
fn files_outside_module_trees_are_not_included() {
    let units = extract(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", ""),
        ("src/bin_helper.rs", "fn f() {}"),
    ]);
    assert!(units.is_empty());
}
