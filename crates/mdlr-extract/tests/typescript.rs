use mdlr_core::{Unit, UnitKind};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Extract one file written at `rel` under a fresh directory; units by id.
fn extract_file(rel: &str, source: &str) -> HashMap<String, Unit> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let root = std::env::temp_dir().join(format!(
        "mdlr-extract-ts-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, source).unwrap();
    let files = mdlr_extract::project_files(&root);
    let units = mdlr_extract::extract(&root, &files);
    std::fs::remove_dir_all(&root).unwrap();
    units
        .into_iter()
        .flat_map(|f| f.units)
        .map(|u| (u.id.clone(), u))
        .collect()
}

fn extract(source: &str) -> HashMap<String, Unit> {
    extract_file("src/test.ts", source)
}

fn ids(units: &HashMap<String, Unit>) -> Vec<&str> {
    let mut ids: Vec<&str> = units.keys().map(String::as_str).collect();
    ids.sort();
    ids
}

fn lines(unit: &Unit) -> (usize, usize) {
    (unit.span.start_line, unit.span.end_line)
}

fn cognitive(body: &str) -> usize {
    let units = extract(&format!("function f(a, b, c) {{\n{body}\n}}\n"));
    units["src/test.ts::f"].cognitive_complexity
}

// ---- Units ----

#[test]
fn function_declaration() {
    let units = extract(
        r#"
export async function greet(name: string): Promise<string> {
    return "hello " + name;
}
"#,
    );
    let f = &units["src/test.ts::greet"];
    assert_eq!(f.kind, UnitKind::Function);
    assert_eq!(f.file, PathBuf::from("src/test.ts"));
    assert_eq!(lines(f), (2, 4));
    assert!(!f.partial);
}

#[test]
fn arrow_function_const_spans_the_declarator() {
    let units = extract(
        r#"
const add = (a: number, b: number) =>
    a + b;
"#,
    );
    let f = &units["src/test.ts::add"];
    assert_eq!(f.kind, UnitKind::Function);
    assert_eq!(lines(f), (2, 3));
}

#[test]
fn function_expression_const() {
    let units = extract(
        r#"
const multiply = function(a: number, b: number) {
    return a * b;
};
const typed = ((x: number) => x) as Fn;
const checked = function* () {} satisfies Gen;
"#,
    );
    assert_eq!(units["src/test.ts::multiply"].kind, UnitKind::Function);
    assert!(units.contains_key("src/test.ts::checked"));
    // Parentheses are not looked through.
    assert!(!units.contains_key("src/test.ts::typed"));
}

#[test]
fn destructured_and_non_function_declarators_are_not_units() {
    let units = extract(
        r#"
const { a = () => 1 } = obj;
const n = 1;
const handlers = { onClick: () => go(), method() { return 1; } };
"#,
    );
    assert!(units.is_empty(), "got {:?}", ids(&units));
}

#[test]
fn class_and_methods() {
    let units = extract(
        r#"
class Foo {
    bar(x: number): number {
        return x * 2;
    }
}
"#,
    );
    let s = &units["src/test.ts::Foo"];
    assert_eq!(s.kind, UnitKind::Struct);
    assert_eq!(lines(s), (2, 6));
    let m = &units["src/test.ts::Foo::bar"];
    assert_eq!(m.kind, UnitKind::Method);
    assert_eq!(m.parent.as_deref(), Some("src/test.ts::Foo"));
}

#[test]
fn constructor() {
    let units = extract(
        r#"
class Widget {
    name: string;
    constructor(name: string) {
        this.name = name;
    }
}
"#,
    );
    let c = &units["src/test.ts::Widget::constructor"];
    assert_eq!(c.kind, UnitKind::Method);
    assert_eq!(c.parent.as_deref(), Some("src/test.ts::Widget"));
}

#[test]
fn getter_setter() {
    let units = extract(
        r#"
class Box {
    private _value: number = 0;
    get value(): number { return this._value; }
    set value(v: number) { this._value = v; }
    get(): number { return 1; }
}
"#,
    );
    assert_eq!(units["src/test.ts::Box::get_value"].kind, UnitKind::Method);
    assert_eq!(units["src/test.ts::Box::set_value"].kind, UnitKind::Method);
    assert!(units.contains_key("src/test.ts::Box::get"));
}

#[test]
fn private_string_and_numeric_method_names() {
    let units = extract(
        r#"
class C {
    #secret() {}
    get #hidden() { return 1; }
    "quoted name"() {}
    0x10() {}
    [computed]() {}
}
"#,
    );
    assert_eq!(
        ids(&units),
        vec![
            "src/test.ts::C",
            "src/test.ts::C::16",
            "src/test.ts::C::hidden",
            "src/test.ts::C::quoted name",
            "src/test.ts::C::secret",
        ]
    );
}

#[test]
fn method_span_starts_at_its_decorator() {
    let units = extract(
        r#"
class A {
    @log()
    @trace
    run() {}
}
"#,
    );
    assert_eq!(lines(&units["src/test.ts::A::run"]), (3, 5));
}

#[test]
fn abstract_class_starts_at_abstract() {
    let units = extract(
        r#"
@sealed
abstract class Shape {
    abstract area(): number;
}
"#,
    );
    assert_eq!(lines(&units["src/test.ts::Shape"]), (3, 5));
    let area = &units["src/test.ts::Shape::area"];
    assert_eq!(area.kind, UnitKind::Method);
    assert_eq!(area.cognitive_complexity, 0);
}

#[test]
fn overloads_collapse_into_the_implementation() {
    let units = extract(
        r#"
function parse(x: string): number;
function parse(x: number): number;
function parse(x: any): number {
    return 1;
}
declare function ambient(a: string): void;
declare function ambient(a: number): void;
class K {
    m(a: string): void;
    m(a: any) {}
}
"#,
    );
    let parse = &units["src/test.ts::parse"];
    assert_eq!(lines(parse), (4, 6));
    assert_eq!(lines(&units["src/test.ts::ambient"]), (8, 8));
    assert_eq!(lines(&units["src/test.ts::K::m"]), (11, 11));
}

#[test]
fn export_default_function() {
    let units = extract(
        r#"
export default function handler() {
    console.log("hello");
}
"#,
    );
    let f = &units["src/test.ts::handler"];
    assert_eq!(f.kind, UnitKind::Function);
    assert!(f.calls.contains(&"console.log".to_string()));
}

#[test]
fn export_default_anonymous() {
    let arrow = extract("export default () => {\n    return 42;\n};\n");
    let f = &arrow["src/test.ts::default"];
    assert_eq!(f.kind, UnitKind::Function);
    assert_eq!(lines(f), (1, 3));

    let function =
        extract("export default function () {\n    function inner() {}\n}\n");
    assert!(function.contains_key("src/test.ts::default"));
    assert!(function.contains_key("src/test.ts::default::inner"));

    let class = extract("export default class {\n    run() {}\n}\n");
    assert_eq!(class["src/test.ts::default"].kind, UnitKind::Struct);
    assert!(class.contains_key("src/test.ts::default::run"));
}

#[test]
fn nested_function_declarations_and_classes() {
    let units = extract(
        r#"
function outer() {
    function inner() {
        return 42;
    }
    const arrow = () => 1;
    class Local {
        m() {}
    }
    return inner();
}
"#,
    );
    assert_eq!(
        ids(&units),
        vec![
            "src/test.ts::outer",
            "src/test.ts::outer::Local",
            "src/test.ts::outer::Local::m",
            "src/test.ts::outer::arrow",
            "src/test.ts::outer::inner",
        ]
    );
    assert_eq!(
        units["src/test.ts::outer::Local::m"].parent.as_deref(),
        Some("src/test.ts::outer::Local")
    );
}

#[test]
fn nothing_is_extracted_inside_function_expressions_or_methods() {
    let units = extract(
        r#"
const f = () => {
    function hidden() {}
};
describe("x", function () {
    function alsoHidden() {}
});
class C {
    m() {
        function inMethod() {}
    }
}
"#,
    );
    assert_eq!(
        ids(&units),
        vec!["src/test.ts::C", "src/test.ts::C::m", "src/test.ts::f"]
    );
}

#[test]
fn functions_in_namespaces_and_blocks_are_top_level() {
    let units = extract(
        r#"
namespace NS {
    export function inNamespace() {}
}
if (cond) {
    function inBlock() {}
}
"#,
    );
    assert_eq!(
        ids(&units),
        vec!["src/test.ts::inBlock", "src/test.ts::inNamespace"]
    );
}

#[test]
fn javascript_and_jsx_files() {
    let units = extract_file(
        "src/app.js",
        r#"
function hello(name) {
    console.log("hello " + name);
}

class App {
    run() {
        hello("world");
        return <div>{name}</div>;
    }
}
"#,
    );
    assert!(units.contains_key("src/app.js::hello"));
    assert!(units.contains_key("src/app.js::App"));
    assert!(
        units["src/app.js::App::run"].calls.contains(&"hello".to_string())
    );
}

#[test]
fn syntax_errors_mark_units_partial() {
    let units = extract(
        r#"
function broken() {
    let x = ;
}
function fine() {}
"#,
    );
    assert!(units["src/test.ts::broken"].partial);
    assert!(!units["src/test.ts::fine"].partial);
}

// ---- Calls ----

fn calls_of(body: &str) -> Vec<String> {
    let units = extract(&format!("function f() {{\n{body}\n}}\n"));
    units["src/test.ts::f"].calls.clone()
}

#[test]
fn calls_functions_methods_and_constructors() {
    assert_eq!(
        calls_of(
            "helper(); console.log(1); arr.push(4); new Map(); new a.B(); \
             this.save(); this.store.flush(); this.#tick(); helper();"
        ),
        vec![
            "helper",
            "console.log",
            "arr.push",
            "Map",
            "a.B",
            "this.save",
            "this.store.flush",
            "this.tick",
        ]
    );
}

#[test]
fn calls_through_optional_chains_and_non_null() {
    assert_eq!(
        calls_of("a?.b(); f?.(); x.y?.z(); g!(); h.i!();"),
        vec!["a.b", "f", "x.y.z", "g", "h.i"]
    );
}

#[test]
fn calls_with_type_arguments() {
    assert_eq!(
        calls_of(
            "const x = await load<T>(p); if (!isA<number>(v)) {} \
             a && check<T>(b); y = 1 + count<T>(z);"
        ),
        vec!["load", "isA", "check", "count"]
    );
}

#[test]
fn unnamed_callees_are_not_calls() {
    assert_eq!(
        calls_of(
            "a[b](); super.m(); (x as any)(); tag`t`; import('m'); \
             getFn()(); obj.list[0].go();"
        ),
        vec!["getFn"]
    );
}

#[test]
fn chained_calls_and_arguments() {
    assert_eq!(
        calls_of("builder().add(make(1)).build();"),
        vec!["builder", "make"]
    );
}

#[test]
fn calls_in_callbacks_count_but_not_calls_in_nested_units() {
    assert_eq!(
        calls_of(
            "items.forEach(x => helper(x)); run(function () { other(); }); \
             function inner() { deep(); }"
        ),
        vec!["items.forEach", "helper", "run", "other"]
    );
}

#[test]
fn calls_in_object_methods_count_but_not_calls_in_class_methods() {
    // `C::m` is a unit of its own; an object method is not.
    let units = extract(
        "function f() { const o = { m() { fromObject(); } }; \
         class C { m() { fromClass(); } } }\n",
    );
    assert_eq!(units["src/test.ts::f"].calls, vec!["fromObject"]);
    assert_eq!(units["src/test.ts::f::C::m"].calls, vec!["fromClass"]);
}

#[test]
fn calls_of_expression_bodied_arrow() {
    let units = extract("const f = (x) => g(h(x));\n");
    assert_eq!(units["src/test.ts::f"].calls, vec!["g", "h"]);
}

#[test]
fn calls_no_calls() {
    assert!(calls_of("return 2 * 3;").is_empty());
}

// ---- Cognitive complexity ----

#[test]
fn cognitive_if_else_chain() {
    // if +1, else if +1, else +1
    assert_eq!(cognitive("if (a) {} else if (b) {} else {}"), 3);
}

#[test]
fn cognitive_else_if_inside_nesting_pays_the_nesting() {
    // for +1; if +2; else-if +2; else +1
    assert_eq!(cognitive("for (;;) { if (a) {} else if (b) {} else {} }"), 6);
}

#[test]
fn cognitive_nesting() {
    // while +1, for-of +2, if +3
    assert_eq!(cognitive("while (a) { for (const x of b) { if (x) {} } }"), 6);
}

#[test]
fn cognitive_logical_operators() {
    // each && and || +1; ?? is free
    assert_eq!(cognitive("return a && b && c || d ?? e;"), 3);
    // the condition is not nested: if +1, && +1
    assert_eq!(cognitive("if (a && b) {}"), 2);
}

#[test]
fn cognitive_ternary() {
    // ternary +1, nested ternary in a branch +2
    assert_eq!(cognitive("return a ? (b ? 1 : 2) : 3;"), 3);
    // ternary in the condition is not nested
    assert_eq!(cognitive("return (a ? b : c) ? 1 : 2;"), 2);
}

#[test]
fn cognitive_switch_try_catch_and_loops() {
    // switch +1, if in case +2
    assert_eq!(cognitive("switch (a) { case 1: if (b) {} break; }"), 3);
    // try is free; catch +1, if in catch +2, if in try +1
    assert_eq!(cognitive("try { if (a) {} } catch (e) { if (b) {} }"), 4);
    // do-while +1, for-in +1
    assert_eq!(cognitive("do {} while (a); for (const k in b) {}"), 2);
}

#[test]
fn cognitive_skips_nested_functions_but_not_methods() {
    assert_eq!(
        cognitive(
            "const g = () => { if (a) {} }; \
             items.map(function (x) { return x && y; }); \
             function inner() { if (b) {} }"
        ),
        0
    );
    // if in an object method +1, if in a class method +1
    assert_eq!(
        cognitive(
            "const o = { m() { if (a) {} } }; class C { m() { if (b) {} } }"
        ),
        2
    );
}

#[test]
fn cognitive_of_methods_and_arrows() {
    let units = extract(
        r#"
class C {
    m(x) {
        if (x) { return x ? 1 : 2; }
    }
}
const f = (x) => x && y;
"#,
    );
    // if +1, ternary +2
    assert_eq!(units["src/test.ts::C::m"].cognitive_complexity, 3);
    assert_eq!(units["src/test.ts::f"].cognitive_complexity, 1);
}
