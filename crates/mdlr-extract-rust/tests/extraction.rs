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

/// Run the extractor on a temp project and return units keyed by id.
fn extract(lib_rs: &str) -> HashMap<String, Unit> {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = tmp.path();

    std::fs::write(
        root.join("Cargo.toml"),
        r#"[package]
name = "test_crate"
version = "0.1.0"
edition = "2021"

[lib]
path = "src/lib.rs"
"#,
    )
    .expect("write Cargo.toml");

    std::fs::create_dir_all(root.join("src")).expect("mkdir src");
    std::fs::write(root.join("src/lib.rs"), lib_rs).expect("write lib.rs");

    let output_dir = root.join("output");
    std::fs::create_dir_all(&output_dir).expect("mkdir output");

    mdlr_extract_rust::extract(
        &root.join("Cargo.toml"),
        &output_dir,
        None,
        &[],
        root,
    )
    .expect("run extractor");

    let json_files: Vec<PathBuf> = find_json_files(&output_dir);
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

// ---- Call extraction tests ----

#[test]
fn calls_function_call() {
    let units = extract(
        r#"
fn helper() -> i32 { 42 }

pub fn caller() -> i32 {
    helper()
}
"#,
    );

    let f = &units["test_crate::caller"];
    assert!(
        f.calls.iter().any(|c| c.contains("helper")),
        "caller should call helper, got {:?}",
        f.calls
    );
}

#[test]
fn calls_method_call() {
    let units = extract(
        r#"
pub fn stringy() -> String {
    let s = String::from("hello");
    s.to_uppercase()
}
"#,
    );

    let f = &units["test_crate::stringy"];
    assert!(
        f.calls.iter().any(|c| c.contains("to_uppercase")),
        "should detect to_uppercase call, got {:?}",
        f.calls
    );
}

/// Extract `source` and assert that `test_crate::caller` calls each of
/// `expected` (full unit ids) and none of `unexpected`. Returns the units.
fn assert_caller_calls(
    source: &str,
    expected: &[&str],
    unexpected: &[&str],
) -> HashMap<String, Unit> {
    let units = extract(source);
    let calls = &units["test_crate::caller"].calls;
    for id in expected {
        assert!(calls.iter().any(|c| c == id), "missing {id}, got {calls:?}");
    }
    for id in unexpected {
        assert!(
            !calls.iter().any(|c| c == id),
            "unexpected {id}, got {calls:?}"
        );
    }
    units
}

#[test]
fn calls_inherent_method_records_impl_type() {
    // The method ids must match the ids the methods' own units get.
    let source = r#"
pub struct Counter;
impl Counter {
    pub fn new() -> Self { Counter }
    pub fn bump(&self) {}
}
pub fn caller() {
    let c = Counter::new();
    c.bump();
}
"#;
    let methods = ["test_crate::Counter::new", "test_crate::Counter::bump"];
    let units = assert_caller_calls(source, &methods, &[]);
    for id in methods {
        assert!(units.contains_key(id), "{id} should be a unit id");
    }
}

#[test]
fn calls_inside_macro_arguments() {
    assert_caller_calls(
        r#"
macro_rules! twice { ($e:expr) => { ($e, $e) }; }
pub fn helper() -> u32 { 1 }
pub fn caller() -> (u32, u32) {
    twice!(helper())
}
"#,
        &["test_crate::helper"],
        &[],
    );
}

#[test]
fn calls_inside_unexpanded_std_macros() {
    assert_caller_calls(
        r#"
pub fn helper() -> u32 { 1 }
pub fn render() -> u32 { 2 }
pub fn fill() -> u32 { 3 }
pub fn caller() {
    println!("{} {}", helper(), format!("{}", render()));
    let _v = vec![fill(); 2];
}
"#,
        &["test_crate::helper", "test_crate::render", "test_crate::fill"],
        &[],
    );
}

#[test]
fn calls_function_used_as_value() {
    // Only functions count when not in callee position.
    assert_caller_calls(
        r#"
pub struct Point;
pub const LIMIT: u32 = 3;
pub fn handler() {}
pub fn caller() -> [(u32, fn()); 1] {
    let _p = Point;
    [(LIMIT, handler)]
}
"#,
        &["test_crate::handler"],
        &["test_crate::Point", "test_crate::LIMIT"],
    );
}

#[test]
fn calls_no_calls() {
    let units = extract(
        r#"
pub fn pure(x: i32) -> i32 {
    x * 2
}
"#,
    );

    let f = &units["test_crate::pure"];
    assert!(
        f.calls.is_empty(),
        "pure function should have no calls, got {:?}",
        f.calls
    );
}

// ---- Field access tests ----

#[test]
fn field_read() {
    let units = extract(
        r#"
pub struct Point { pub x: f64, pub y: f64 }

impl Point {
    pub fn sum(&self) -> f64 {
        self.x + self.y
    }
}
"#,
    );

    let f = &units["test_crate::Point::sum"];
    assert!(
        f.reads.contains(&"x".to_string()),
        "should read x, got {:?}",
        f.reads
    );
    assert!(
        f.reads.contains(&"y".to_string()),
        "should read y, got {:?}",
        f.reads
    );
    assert!(f.writes.is_empty(), "should have no writes, got {:?}", f.writes);
}

#[test]
fn field_write() {
    let units = extract(
        r#"
pub struct Counter { pub count: i32 }

impl Counter {
    pub fn increment(&mut self) {
        self.count += 1;
    }
}
"#,
    );

    let f = &units["test_crate::Counter::increment"];
    assert!(
        f.writes.contains(&"count".to_string()),
        "should write count, got {:?}",
        f.writes
    );
}

#[test]
fn field_read_and_write() {
    let units = extract(
        r#"
pub struct Acc { pub total: i32, pub count: i32 }

impl Acc {
    pub fn add(&mut self, value: i32) {
        self.total += value;
        self.count += 1;
    }

    pub fn average(&self) -> f64 {
        self.total as f64 / self.count as f64
    }
}
"#,
    );

    let add = &units["test_crate::Acc::add"];
    assert!(
        add.writes.contains(&"total".to_string()),
        "add should write total"
    );
    assert!(
        add.writes.contains(&"count".to_string()),
        "add should write count"
    );

    let avg = &units["test_crate::Acc::average"];
    assert!(
        avg.reads.contains(&"total".to_string()),
        "average should read total"
    );
    assert!(
        avg.reads.contains(&"count".to_string()),
        "average should read count"
    );
    assert!(avg.writes.is_empty(), "average should have no writes");
}

// ---- Struct extraction tests ----

#[test]
fn struct_extracted() {
    let units = extract(
        r#"
pub struct Widget { pub name: String }
"#,
    );

    let s = &units["test_crate::Widget"];
    assert_eq!(s.kind, "Struct");
}

// ---- Parent tracking tests ----

#[test]
fn method_has_parent() {
    let units = extract(
        r#"
pub struct Dog { pub name: String }

impl Dog {
    pub fn bark(&self) -> &str { "woof" }
}
"#,
    );

    let method = &units["test_crate::Dog::bark"];
    assert_eq!(method.kind, "Method");
    assert!(
        method.parent.as_ref().is_some_and(|p| p.contains("Dog")),
        "method should have Dog as parent, got {:?}",
        method.parent
    );
}

// ---- Parameter field access tests ----

#[test]
fn param_field_read() {
    let units = extract(
        r#"
pub struct Point { pub x: f64, pub y: f64 }

pub fn distance(p: &Point) -> f64 {
    p.x * p.x + p.y * p.y
}
"#,
    );

    let f = &units["test_crate::distance"];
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
pub struct Point { pub x: f64, pub y: f64 }

pub fn reset(p: &mut Point) {
    p.x = 0.0;
}
"#,
    );

    let f = &units["test_crate::reset"];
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
pub fn run_it(s: String) {
    s.len();
}
"#,
    );

    let f = &units["test_crate::run_it"];
    // s.len() is a method call, not a field read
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
pub struct Point { pub x: f64, pub y: f64 }

impl Point {
    pub fn add(&mut self, other: &Point) {
        self.x += other.x;
        self.y += other.y;
    }
}
"#,
    );

    let f = &units["test_crate::Point::add"];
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
