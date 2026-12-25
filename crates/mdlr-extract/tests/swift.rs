use mdlr_core::{Unit, UnitKind};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Extract a project of `(path, source)` files; units by id.
fn extract_files(files: &[(&str, &str)]) -> HashMap<String, Unit> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let root = std::env::temp_dir().join(format!(
        "mdlr-extract-swift-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    for (rel, source) in files {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, source).unwrap();
    }
    let paths = mdlr_extract::project_files(&root);
    let units = mdlr_extract::extract(&root, &paths);
    std::fs::remove_dir_all(&root).unwrap();
    units
        .into_iter()
        .flat_map(|f| f.units)
        .map(|u| (u.id.clone(), u))
        .collect()
}

fn extract(source: &str) -> HashMap<String, Unit> {
    extract_files(&[("App/A.swift", source)])
}

fn ids(units: &HashMap<String, Unit>) -> Vec<&str> {
    let mut ids: Vec<&str> = units
        .keys()
        .map(|id| id.strip_prefix("App/A.swift::").unwrap_or(id))
        .collect();
    ids.sort();
    ids
}

fn lines(unit: &Unit) -> (usize, usize) {
    (unit.span.start_line, unit.span.end_line)
}

/// The calls of the unit `App/A.swift::<id>`, without the file prefix.
fn calls<'a>(units: &'a HashMap<String, Unit>, id: &str) -> Vec<&'a str> {
    units[&format!("App/A.swift::{id}")]
        .calls
        .iter()
        .map(|c| c.strip_prefix("App/A.swift::").unwrap_or(c))
        .collect()
}

fn cognitive(body: &str) -> usize {
    let units = extract(&format!("func f() {{\n{body}\n}}\n"));
    let unit = &units["App/A.swift::f()"];
    assert!(!unit.partial, "syntax error in test source");
    unit.cognitive_complexity
}

// ---- Units ----

#[test]
fn types_and_members() {
    let units = extract(
        r#"
@MainActor
final class Store: Base {
    init(url: URL) { load() }
    convenience init?(_ s: String) { return nil }
    init() {}
    deinit { stop() }
    static func make<T>(_ t: T, at i: Int = 0) async throws -> Store { }
    subscript(i: Int) -> Int { i }
}
struct S {}
enum E { case a, b; func f() {} }
actor A { func g() {} }
protocol P { var x: Int { get }; func h() }
"#,
    );
    assert_eq!(
        ids(&units),
        [
            "A",
            "A::g()",
            "E",
            "E::f()",
            "P",
            "S",
            "Store",
            "Store::deinit",
            "Store::init(_:)",
            "Store::init(url:)",
            "Store::make(_:at:)",
            "Store::subscript(_:)",
        ]
    );
    let store = &units["App/A.swift::Store"];
    assert_eq!(store.kind, UnitKind::Struct);
    assert_eq!(lines(store), (2, 10));
    let make = &units["App/A.swift::Store::make(_:at:)"];
    assert_eq!(make.kind, UnitKind::Method);
    assert_eq!(make.parent.as_deref(), Some("App/A.swift::Store"));
}

#[test]
fn delegate_methods_are_told_apart_by_labels() {
    let units = extract(
        r#"
extension VC: UITableViewDelegate {
    func tableView(_ t: UITableView, cellForRowAt i: IndexPath) -> C { }
    func tableView(_ t: UITableView, didSelectRowAt i: IndexPath) { }
}
"#,
    );
    assert_eq!(
        ids(&units),
        ["VC::tableView(_:cellForRowAt:)", "VC::tableView(_:didSelectRowAt:)"]
    );
}

#[test]
fn repeated_ids_are_numbered() {
    let units = extract(
        "func f(_ x: Int) {}\nfunc f(_ x: String) {}\nfunc f(_ x: Bool) {}\n",
    );
    assert_eq!(ids(&units), ["f(_:)", "f(_:)_1", "f(_:)_2"]);
    assert_eq!(lines(&units["App/A.swift::f(_:)_1"]), (2, 2));
}

#[test]
fn properties_with_code_are_units() {
    let units = extract(
        r#"
class V {
    let stored = 1
    var typed: Int
    var computed: Int { 1 }
    var both: Int {
        get { a() }
        set { b() }
    }
    @Published var observed = 0 {
        didSet { c() }
    }
    lazy var label: UILabel = {
        UILabel()
    }()
    let handler: () -> Void = { d() }
}
"#,
    );
    assert_eq!(
        ids(&units),
        [
            "V",
            "V::both",
            "V::computed",
            "V::handler",
            "V::label",
            "V::observed"
        ]
    );
    assert_eq!(lines(&units["App/A.swift::V::label"]), (13, 15));
}

#[test]
fn extension_members_belong_to_the_extended_type() {
    let units = extract(
        "extension Outer.Inner { func f() {} }\nextension [Int] { func g() {} }\n",
    );
    let f = &units["App/A.swift::Outer::Inner::f()"];
    assert_eq!(f.parent.as_deref(), Some("App/A.swift::Outer::Inner"));
    assert!(!units.contains_key("App/A.swift::Outer::Inner"));
    assert_eq!(units.len(), 2, "got {:?}", ids(&units));
}

#[test]
fn nested_functions_are_units_with_their_own_code() {
    let units = extract(
        r#"
class C {
    func outer() {
        func inner() { if a { helper() } }
        inner()
    }
    func helper() {}
}
"#,
    );
    let inner = &units["App/A.swift::C::outer()::inner()"];
    assert_eq!(inner.kind, UnitKind::Function);
    assert_eq!(inner.cognitive_complexity, 1);
    assert_eq!(units["App/A.swift::C::outer()"].cognitive_complexity, 0);
    assert_eq!(calls(&units, "C::outer()"), ["C::outer()::inner()"]);
    assert_eq!(calls(&units, "C::outer()::inner()"), ["C::helper()"]);
}

#[test]
fn dependencies_and_generated_files_are_skipped() {
    let source = "func f() {}\n";
    let units = extract_files(&[
        ("Pods/Lib/A.swift", source),
        ("Carthage/Checkouts/Lib/A.swift", source),
        ("App/Assets.generated.swift", source),
        ("App/Model.pb.swift", source),
        ("App/Query.graphql.swift", source),
        ("App/B.swift", source),
    ]);
    assert_eq!(ids(&units), ["App/B.swift::f()"]);
}

#[test]
fn empty_tuples_are_not_syntax_errors() {
    let units =
        extract("func f() { send(()) }\nfunc g() { let = = }\nfunc h() {}\n");
    assert!(!units["App/A.swift::f()"].partial);
    assert!(units["App/A.swift::g()"].partial);
    assert!(!units["App/A.swift::h()"].partial);
}

#[test]
fn initializers_that_cannot_be_shared_are_marked() {
    let units = extract(
        r#"
class V: UIView {
    init(a: Int) { super.init(frame: .zero) }
    required init?(coder: NSCoder) { fatalError("not implemented") }
    init(b: Int) { super.init(frame: .zero); setUp() }
    init(c: Int) { fatalError("no") }
}
"#,
    );
    let forwards =
        |id: &str| units[&format!("App/A.swift::V::{id}")].forwards_to_super;
    assert!(forwards("init(a:)"));
    assert!(forwards("init(coder:)"));
    assert!(!forwards("init(b:)"));
    assert!(!forwards("init(c:)"));
}

// ---- Cognitive complexity ----

#[test]
fn branches_score_their_nesting() {
    assert_eq!(cognitive("if a { }"), 1);
    assert_eq!(cognitive("if a { if b { } }"), 3);
    assert_eq!(cognitive("for x in xs { while a { } }"), 3);
    assert_eq!(cognitive("repeat { if a { } } while b"), 3);
    assert_eq!(cognitive("switch a { case 1: if b { }\ndefault: break }"), 3);
    assert_eq!(cognitive("let x = a ? 1 : (b ? 2 : 3)"), 3);
    assert_eq!(cognitive("do { if a { } } catch { if b { } }"), 4);
}

#[test]
fn else_scores_one_and_else_if_scores_as_the_first_if() {
    assert_eq!(cognitive("if a { } else { }"), 2);
    assert_eq!(cognitive("if a { } else if b { }"), 2);
    assert_eq!(cognitive("if a { } else if b { } else { }"), 3);
}

#[test]
fn logical_operators_score_one_each() {
    assert_eq!(cognitive("if a && b || c { }"), 3);
    assert_eq!(cognitive("let x = a ?? b"), 0);
}

#[test]
fn guard_scores_one_at_any_depth_unless_it_unwraps_self() {
    assert_eq!(cognitive("guard let x else { return }"), 1);
    assert_eq!(cognitive("if a { guard b else { return } }"), 2);
    assert_eq!(cognitive("guard let self else { return }"), 0);
    assert_eq!(cognitive("guard let self = self else { return }"), 0);
    // `view` is as long as `self`.
    assert_eq!(cognitive("guard let view else { return }"), 1);
    assert_eq!(cognitive("guard let self, ready else { return }"), 1);
}

#[test]
fn closures_count_at_the_current_depth() {
    assert_eq!(cognitive("VStack { HStack { if a { Text(b) } } }"), 1);
    assert_eq!(cognitive("if a { xs.forEach { if $0 { } } }"), 3);
}

// ---- Calls ----

#[test]
fn members_and_globals_resolve_across_files() {
    let units = extract_files(&[
        (
            "App/A.swift",
            r#"
class VM: Base {
    func load() { fetch(); self.save(at: 1); inherited(); helper(); print(1) }
}
"#,
        ),
        (
            "App/B.swift",
            "extension VM { func fetch() {}\nfunc save(at i: Int) {} }\n",
        ),
        ("Core/C.swift", "class Base { func inherited() {} }\n"),
        ("Core/D.swift", "func helper() {}\n"),
    ]);
    assert_eq!(
        calls(&units, "VM::load()"),
        [
            "App/B.swift::VM::fetch()",
            "App/B.swift::VM::save(at:)",
            "Core/C.swift::Base::inherited()",
            "Core/D.swift::helper()",
        ]
    );
}

#[test]
fn receiver_types_come_from_declarations() {
    let units = extract(
        r#"
class API { static let shared = API(); func get() -> Reply { }; init() { go() } }
class Other { func get() {}; func go() {} }
struct Reply { func go() {} }
class C {
    let api: API
    @StateObject var inferred = API()
    @Environment(API.self) private var env
    func property() { api.get() }
    func inferredProperty() { inferred.get() }
    func environment() { env.get() }
    func parameter(_ a: API?) { a?.get() }
    func local() { let a = API(); a.get() }
    func optionalBinding(_ a: API?) { if let a { a.get() } }
    func cast(_ x: Any) { (x as? API)?.get() }
    func shared() { API.shared.get() }
    func chain() async { await api.get().go() }
    func unknown() { x.get() }
}
"#,
    );
    let get = "API::get()";
    for method in [
        "property()",
        "inferredProperty()",
        "environment()",
        "parameter(_:)",
        "optionalBinding(_:)",
        "cast(_:)",
        "shared()",
    ] {
        assert_eq!(calls(&units, &format!("C::{method}")), [get], "{method}");
    }
    assert_eq!(calls(&units, "C::local()"), ["API::init()", get]);
    let mut chain = calls(&units, "C::chain()");
    chain.sort();
    assert_eq!(chain, [get, "Reply::go()"]);
    // Two types have a `get()`, so the receiver could be either.
    assert!(calls(&units, "C::unknown()").is_empty());
}

#[test]
fn labels_pick_the_overload() {
    let units = extract(
        r#"
class C {
    func f(_ x: Int) {}
    func f(at x: Int, animated: Bool = true, done: () -> Void) {}
    func g(_ xs: Int..., by y: Int) {}
    func plain() { f(1) }
    func trailing() { f(at: 1) { } }
    func variadic() { g(1, 2, 3, by: 4) }
    func none() { f(from: 1) }
}
"#,
    );
    assert_eq!(calls(&units, "C::plain()"), ["C::f(_:)"]);
    assert_eq!(calls(&units, "C::trailing()"), ["C::f(at:animated:done:)"]);
    assert_eq!(calls(&units, "C::variadic()"), ["C::g(_:by:)"]);
    assert!(calls(&units, "C::none()").is_empty());
}

#[test]
fn a_view_calls_the_body_of_the_views_it_builds() {
    let units = extract(
        r#"
struct Parent: View {
    var body: some View { VStack { header; Row(id: 1) } }
    var header: some View { Titled("x") }
}
struct Row: View { let id: Int; var body: some View { Text("a") } }
struct Titled: View {
    init(_ s: String) { log(s) }
    var body: some View { Text("b") }
}
"#,
    );
    assert_eq!(
        calls(&units, "Parent::body"),
        ["Parent::header", "Row", "Row::body"]
    );
    assert_eq!(
        calls(&units, "Parent::header"),
        ["Titled::init(_:)", "Titled::body"]
    );
}

#[test]
fn selectors_and_function_values_are_calls() {
    let units = extract(
        r##"
class VC {
    func a() { b.addTarget(self, action: #selector(tap(_:)), for: .down) }
    func c() { b.add(#selector(VC.back)) }
    func d() { Button("x", action: back) }
    @objc func tap(_ s: Any) {}
    func tap(twice: Any) {}
    @objc func back() {}
}
"##,
    );
    assert_eq!(calls(&units, "VC::a()"), ["VC::tap(_:)"]);
    assert_eq!(calls(&units, "VC::c()"), ["VC::back()"]);
    assert_eq!(calls(&units, "VC::d()"), ["VC::back()"]);
}

#[test]
fn a_protocol_call_reaches_every_conforming_type() {
    let units = extract(
        r#"
protocol Service { func load() }
class Live: Service { func load() {} }
class Mock: Service { func load() {} }
class Unrelated { func load() {} }
class C { let s: any Service; func go() { s.load() } }
"#,
    );
    assert_eq!(calls(&units, "C::go()"), ["Live::load()", "Mock::load()"]);
}

#[test]
fn unknown_receivers_match_only_telling_names() {
    let units = extract(
        r#"
class Path { func append(_ x: Int) {}; func navigate(to x: Int) {} }
class Button2: UIButton { override func setTitle(_ t: String) {} }
extension View { func card() {} }
class C {
    func a() { x.append(1) }
    func b() { x.navigate(to: 1) }
    func c() { x.setTitle("t") }
    func d() { Text("a").padding().card() }
    func e(_ s: String) { s.navigate(to: 1) }
}
"#,
    );
    assert!(calls(&units, "C::a()").is_empty());
    assert_eq!(calls(&units, "C::b()"), ["Path::navigate(to:)"]);
    assert!(calls(&units, "C::c()").is_empty());
    assert_eq!(calls(&units, "C::d()"), ["View::card()"]);
    assert!(calls(&units, "C::e(_:)").is_empty());
}

#[test]
fn local_names_hide_members() {
    let units = extract(
        r#"
class C {
    var title: String { "" }
    func done() {}
    func a(done: () -> Void) { done() }
    func b() { let title = ""; print(title) }
    func c() { xs.map { title in title } }
    func d() { print(title) }
    func e() { set(.title) }
}
"#,
    );
    assert!(calls(&units, "C::a(done:)").is_empty());
    assert!(calls(&units, "C::b()").is_empty());
    assert!(calls(&units, "C::c()").is_empty());
    assert_eq!(calls(&units, "C::d()"), ["C::title"]);
    assert!(calls(&units, "C::e()").is_empty());
}

#[test]
fn the_nearest_of_two_same_named_types_wins() {
    let row = "struct Row { init() { go() } }\n";
    let units = extract_files(&[
        ("App/Views/Row.swift", row),
        ("Watch/Views/Row.swift", row),
        ("Watch/List.swift", "func list() { Row() }\n"),
    ]);
    assert_eq!(
        units["Watch/List.swift::list()"].calls,
        ["Watch/Views/Row.swift::Row::init()"]
    );
}
