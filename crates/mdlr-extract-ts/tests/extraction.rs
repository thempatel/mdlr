use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize)]
struct FileCacheEntry {
    units: Vec<Unit>,
}

#[derive(Debug, Deserialize)]
struct Unit {
    id: String,
    kind: String,
    reads: Vec<String>,
    writes: Vec<String>,
    calls: Vec<String>,
    #[serde(default)]
    parent: Option<String>,
}

/// Run the extractor on a temp directory with a single TS file and return units keyed by id.
fn extract(source: &str) -> HashMap<String, Unit> {
    extract_file("src/test.ts", source)
}

fn extract_file(rel_path: &str, source: &str) -> HashMap<String, Unit> {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = tmp.path();

    let file_path = root.join(rel_path);
    std::fs::create_dir_all(file_path.parent().unwrap()).expect("mkdir");
    std::fs::write(&file_path, source).expect("write source");

    let output_dir = root.join("output");
    std::fs::create_dir_all(&output_dir).expect("mkdir output");

    mdlr_extract_ts::extract(root, &output_dir, Some(1))
        .expect("run extractor");

    let json_files = find_json_files(&output_dir);
    assert!(
        !json_files.is_empty(),
        "no JSON output files in {}",
        output_dir.display()
    );

    let mut units = HashMap::new();
    for json_file in &json_files {
        let content = std::fs::read_to_string(json_file)
            .unwrap_or_else(|e| panic!("read {}: {e}", json_file.display()));
        let entry: FileCacheEntry = serde_json::from_str(&content)
            .unwrap_or_else(|e| panic!("parse {}: {e}", json_file.display()));
        for unit in entry.units {
            units.insert(unit.id.clone(), unit);
        }
    }

    units
}

fn find_files_by_ext(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut results = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                results.extend(find_files_by_ext(&path, ext));
            } else if path.extension().is_some_and(|e| e == ext) {
                results.push(path);
            }
        }
    }
    results
}

fn find_json_files(dir: &Path) -> Vec<PathBuf> {
    find_files_by_ext(dir, "json")
}

// ---- Unit extraction tests ----

#[test]
fn function_declaration() {
    let units = extract(
        r#"
function greet(name: string): string {
    return "hello " + name;
}
"#,
    );

    let f = &units["src/test.ts::greet"];
    assert_eq!(f.kind, "Function");
}

#[test]
fn arrow_function_const() {
    let units = extract(
        r#"
const add = (a: number, b: number) => a + b;
"#,
    );

    let f = &units["src/test.ts::add"];
    assert_eq!(f.kind, "Function");
}

#[test]
fn function_expression_const() {
    let units = extract(
        r#"
const multiply = function(a: number, b: number) {
    return a * b;
};
"#,
    );

    let f = &units["src/test.ts::multiply"];
    assert_eq!(f.kind, "Function");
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
    assert_eq!(s.kind, "Struct");

    let m = &units["src/test.ts::Foo::bar"];
    assert_eq!(m.kind, "Method");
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
    assert_eq!(c.kind, "Method");
    assert_eq!(c.parent.as_deref(), Some("src/test.ts::Widget"));
    assert!(c.writes.contains(&"name".to_string()));
}

#[test]
fn getter_setter() {
    let units = extract(
        r#"
class Box {
    private _value: number = 0;

    get value(): number {
        return this._value;
    }

    set value(v: number) {
        this._value = v;
    }
}
"#,
    );

    let getter = &units["src/test.ts::Box::get_value"];
    assert_eq!(getter.kind, "Method");

    let setter = &units["src/test.ts::Box::set_value"];
    assert_eq!(setter.kind, "Method");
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
    assert_eq!(f.kind, "Function");
    assert!(f.calls.contains(&"console.log".to_string()));
}

#[test]
fn export_default_arrow() {
    let units = extract(
        r#"
export default () => {
    return 42;
};
"#,
    );

    let f = &units["src/test.ts::default"];
    assert_eq!(f.kind, "Function");
}

#[test]
fn nested_named_function() {
    let units = extract(
        r#"
function outer() {
    function inner() {
        return 42;
    }
    return inner();
}
"#,
    );

    assert!(units.contains_key("src/test.ts::outer"));
    assert!(units.contains_key("src/test.ts::outer::inner"));
}

// ---- Call extraction tests ----

#[test]
fn calls_function() {
    let units = extract(
        r#"
function helper(): number { return 42; }

function caller(): number {
    return helper();
}
"#,
    );

    let f = &units["src/test.ts::caller"];
    assert!(
        f.calls.contains(&"helper".to_string()),
        "should call helper, got {:?}",
        f.calls
    );
}

#[test]
fn calls_method() {
    let units = extract(
        r#"
function doStuff() {
    console.log("hello");
    const arr = [1, 2, 3];
    arr.push(4);
}
"#,
    );

    let f = &units["src/test.ts::doStuff"];
    assert!(
        f.calls.contains(&"console.log".to_string()),
        "should call console.log, got {:?}",
        f.calls
    );
    assert!(
        f.calls.contains(&"arr.push".to_string()),
        "should call arr.push, got {:?}",
        f.calls
    );
}

#[test]
fn calls_new_expr() {
    let units = extract(
        r#"
function create() {
    return new Map();
}
"#,
    );

    let f = &units["src/test.ts::create"];
    assert!(
        f.calls.contains(&"Map".to_string()),
        "should call Map (new), got {:?}",
        f.calls
    );
}

#[test]
fn calls_no_calls() {
    let units = extract(
        r#"
function pure(x: number): number {
    return x * 2;
}
"#,
    );

    let f = &units["src/test.ts::pure"];
    assert!(f.calls.is_empty(), "should have no calls, got {:?}", f.calls);
}

// ---- Field access tests ----

#[test]
fn field_read() {
    let units = extract(
        r#"
class Point {
    x: number;
    y: number;

    constructor(x: number, y: number) {
        this.x = x;
        this.y = y;
    }

    sum(): number {
        return this.x + this.y;
    }
}
"#,
    );

    let f = &units["src/test.ts::Point::sum"];
    assert!(f.reads.contains(&"x".to_string()), "should read x");
    assert!(f.reads.contains(&"y".to_string()), "should read y");
    assert!(f.writes.is_empty(), "should have no writes");
}

#[test]
fn field_write() {
    let units = extract(
        r#"
class Counter {
    count: number = 0;

    increment() {
        this.count += 1;
    }
}
"#,
    );

    let f = &units["src/test.ts::Counter::increment"];
    assert!(
        f.writes.contains(&"count".to_string()),
        "should write count, got {:?}",
        f.writes
    );
}

#[test]
fn field_this_method_not_read() {
    let units = extract(
        r#"
class Logger {
    count: number = 0;

    log() {
        this.count += 1;
        this.flush();
    }

    flush() {}
}
"#,
    );

    let f = &units["src/test.ts::Logger::log"];
    assert!(f.writes.contains(&"count".to_string()));
    assert!(f.calls.contains(&"this.flush".to_string()));
    // flush should NOT appear as a field read
    assert!(
        !f.reads.contains(&"flush".to_string()),
        "this.method() should not be a field read, got {:?}",
        f.reads
    );
}

// ---- JS file support ----

#[test]
fn javascript_file() {
    let units = extract_file(
        "src/app.js",
        r#"
function hello(name) {
    console.log("hello " + name);
}

class App {
    run() {
        hello("world");
    }
}
"#,
    );

    assert!(units.contains_key("src/app.js::hello"));
    assert!(units.contains_key("src/app.js::App"));
    assert!(units.contains_key("src/app.js::App::run"));
}

// ---- Parameter field access tests ----

#[test]
fn param_field_read() {
    let units = extract(
        r#"
interface Point { x: number; y: number; }

function distance(p: Point): number {
    return p.x * p.x + p.y * p.y;
}
"#,
    );

    let f = &units["src/test.ts::distance"];
    assert!(
        f.reads.contains(&"p.x".to_string()),
        "should read p.x, got {:?}",
        f.reads
    );
    assert!(
        f.reads.contains(&"p.y".to_string()),
        "should read p.y, got {:?}",
        f.reads
    );
    assert!(f.writes.is_empty(), "should have no writes, got {:?}", f.writes);
}

#[test]
fn param_field_write() {
    let units = extract(
        r#"
interface Point { x: number; y: number; }

function reset(p: Point) {
    p.x = 0;
}
"#,
    );

    let f = &units["src/test.ts::reset"];
    assert!(
        f.writes.contains(&"p.x".to_string()),
        "should write p.x, got {:?}",
        f.writes
    );
}

#[test]
fn param_method_call_not_read() {
    let units = extract(
        r#"
function run_it(s: string) {
    s.trim();
}
"#,
    );

    let f = &units["src/test.ts::run_it"];
    assert!(
        !f.reads.iter().any(|r| r.starts_with("s.")),
        "param.method() should not be a field read, got {:?}",
        f.reads
    );
}

#[test]
fn method_with_param_field_access() {
    let units = extract(
        r#"
class Point {
    x: number;
    y: number;

    constructor(x: number, y: number) {
        this.x = x;
        this.y = y;
    }

    add(other: Point) {
        this.x += other.x;
        this.y += other.y;
    }
}
"#,
    );

    let f = &units["src/test.ts::Point::add"];
    // self fields (bare names)
    assert!(f.writes.contains(&"x".to_string()), "should write x");
    assert!(f.writes.contains(&"y".to_string()), "should write y");
    // param fields (prefixed)
    assert!(
        f.reads.contains(&"other.x".to_string()),
        "should read other.x, got {:?}",
        f.reads
    );
    assert!(
        f.reads.contains(&"other.y".to_string()),
        "should read other.y, got {:?}",
        f.reads
    );
}
