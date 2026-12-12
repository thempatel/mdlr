use mdlr_core::{Unit, UnitKind};
use std::path::{Path, PathBuf};

/// Extract the Python units of a project made of `files` (path, source).
fn extract_project(name: &str, files: &[(&str, &str)]) -> Vec<Unit> {
    let root =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("python").join(name);
    let _ = std::fs::remove_dir_all(&root);
    for (path, source) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, source).unwrap();
    }
    let rels = mdlr_extract::project_files(&root);
    mdlr_extract::extract(&root, &rels)
        .into_iter()
        .flat_map(|f| f.units)
        .collect()
}

fn extract(name: &str, source: &str) -> Vec<Unit> {
    extract_project(name, &[("m.py", source)])
}

fn unit<'a>(units: &'a [Unit], id: &str) -> &'a Unit {
    units.iter().find(|u| u.id == id).unwrap_or_else(|| {
        let ids: Vec<_> = units.iter().map(|u| &u.id).collect();
        panic!("no unit {id} in {ids:?}")
    })
}

fn ids(units: &[Unit]) -> Vec<&str> {
    units.iter().map(|u| u.id.as_str()).collect()
}

/// Cognitive complexity of `m::f` in `source`.
fn cognitive(name: &str, source: &str) -> usize {
    unit(&extract(name, source), "m::f").cognitive_complexity
}

/// Calls of `m::f` in `source`.
fn calls(name: &str, source: &str) -> Vec<String> {
    unit(&extract(name, source), "m::f").calls.clone()
}

#[test]
fn module_path_from_file_path() {
    let units = extract_project(
        "module_path",
        &[
            ("src/pkg/core.py", "def a(): pass\n"),
            ("src/pkg/__init__.py", "def b(): pass\n"),
            ("types.pyi", "def c() -> int: ...\n"),
        ],
    );
    let mut got = ids(&units);
    got.sort();
    assert_eq!(got, ["src.pkg.core::a", "src.pkg::b", "types::c"]);
}

#[test]
fn skips_environment_and_build_dirs() {
    let units = extract_project(
        "skipped_dirs",
        &[
            ("app.py", "def a(): pass\n"),
            ("venv/lib/x.py", "def b(): pass\n"),
            ("pkg/__pycache__/y.py", "def c(): pass\n"),
            ("build/lib/z.py", "def d(): pass\n"),
            ("node_modules/n/w.py", "def e(): pass\n"),
        ],
    );
    assert_eq!(ids(&units), ["app::a"]);
}

#[test]
fn class_with_methods() {
    let units = extract(
        "class_methods",
        "\
class Foo:
    def bar(self, x):
        return self.val + x

    def baz(self):
        pass
",
    );
    assert_eq!(ids(&units), ["m::Foo", "m::Foo.bar", "m::Foo.baz"]);
    assert_eq!(units[0].kind, UnitKind::Struct);
    assert_eq!(units[0].parent, None);
    assert_eq!((units[0].span.start_line, units[0].span.end_line), (1, 6));
    assert_eq!(units[1].kind, UnitKind::Method);
    assert_eq!(units[1].parent.as_deref(), Some("m::Foo"));
    assert_eq!(units[1].file, Path::new("m.py"));
}

#[test]
fn nested_definitions() {
    let units = extract(
        "nested",
        "\
def outer():
    def inner():
        pass

class A:
    def m(self):
        def helper():
            pass
        class Local:
            def n(self):
                pass
",
    );
    assert_eq!(
        ids(&units),
        [
            "m::outer",
            "m::outer.inner",
            "m::A",
            "m::A.m",
            "m::A.m.helper",
            "m::A.m.Local",
            "m::A.m.Local.n",
        ]
    );
    let inner = unit(&units, "m::outer.inner");
    assert_eq!(inner.kind, UnitKind::Function);
    assert_eq!(inner.parent.as_deref(), Some("m::outer"));
    // Any function inside a class is a method, at any depth.
    let helper = unit(&units, "m::A.m.helper");
    assert_eq!(helper.kind, UnitKind::Method);
    assert_eq!(helper.parent.as_deref(), Some("m::A.m"));
    assert_eq!(unit(&units, "m::A.m.Local").kind, UnitKind::Struct);
}

#[test]
fn definitions_under_compound_statements_are_not_units() {
    let units = extract(
        "compound",
        "\
if TYPE_CHECKING:
    def a(): pass
try:
    def b(): pass
except ImportError:
    pass
def f():
    if x:
        def c(): pass
",
    );
    assert_eq!(ids(&units), ["m::f"]);
}

#[test]
fn decorators_async_and_lambdas() {
    let units = extract(
        "decorators",
        "\
import x

@decorator
@other(1)
async def f():
    g = lambda: 1
    await g()

@dataclass
class C:
    @staticmethod
    def s():
        pass
",
    );
    assert_eq!(ids(&units), ["m::f", "m::C", "m::C.s"]);
    let span = |id| {
        let s = &unit(&units, id).span;
        (s.start_line, s.end_line)
    };
    assert_eq!(span("m::f"), (3, 7));
    assert_eq!(span("m::C"), (9, 13));
    assert_eq!(span("m::C.s"), (11, 13));
}

#[test]
fn span_ends_at_last_statement_not_trailing_comments() {
    let units = extract(
        "trailing_comments",
        "\
def f():
    with a:
        b()
    # trailing
    #   comment

def g():
    pass
",
    );
    let s = &unit(&units, "m::f").span;
    assert_eq!((s.start_line, s.end_line, s.end_col), (1, 3, 11));
}

#[test]
fn syntax_error_marks_unit_partial() {
    let units =
        extract("partial", "def f():\n    x = (\n\ndef g():\n    pass\n");
    assert!(units.iter().any(|u| u.partial));
}

// Cognitive complexity.

#[test]
fn cognitive_no_complexity() {
    assert_eq!(cognitive("cog_none", "def f():\n    return 1\n"), 0);
}

#[test]
fn cognitive_single_if() {
    assert_eq!(cognitive("cog_if", "def f():\n    if x:\n        pass\n"), 1);
}

#[test]
fn cognitive_if_else() {
    let source = "\
def f():
    if x:
        pass
    else:
        pass
";
    assert_eq!(cognitive("cog_if_else", source), 2);
}

#[test]
fn cognitive_if_elif_else() {
    let source = "\
def f():
    if x:
        pass
    elif y:
        pass
    else:
        pass
";
    assert_eq!(cognitive("cog_elif", source), 3);
}

#[test]
fn cognitive_nested_if() {
    // outer if: +1, inner if: +1+1
    let source = "\
def f():
    if x:
        if y:
            pass
";
    assert_eq!(cognitive("cog_nested_if", source), 3);
}

#[test]
fn cognitive_for_loop() {
    assert_eq!(
        cognitive("cog_for", "def f():\n    for x in xs:\n        pass\n"),
        1
    );
}

#[test]
fn cognitive_for_with_nested_if() {
    let source = "\
def f():
    for x in xs:
        if x > 0:
            pass
";
    assert_eq!(cognitive("cog_for_if", source), 3);
}

#[test]
fn cognitive_while_loop() {
    assert_eq!(
        cognitive("cog_while", "def f():\n    while x:\n        pass\n"),
        1
    );
}

#[test]
fn cognitive_try_except() {
    let source = "\
def f():
    try:
        pass
    except ValueError:
        pass
    except TypeError:
        pass
";
    assert_eq!(cognitive("cog_try", source), 2);
}

#[test]
fn cognitive_logical_operators() {
    assert_eq!(cognitive("cog_bool", "def f():\n    x = a and b or c\n"), 2);
    assert_eq!(
        cognitive(
            "cog_bool_chain",
            "def f():\n    x = a and b and (c or d)\n"
        ),
        3
    );
    // `not` stops the walk.
    assert_eq!(cognitive("cog_not", "def f():\n    x = not (a and b)\n"), 0);
}

#[test]
fn cognitive_ternary() {
    assert_eq!(
        cognitive("cog_ternary", "def f():\n    x = 1 if cond else 2\n"),
        1
    );
}

#[test]
fn cognitive_deeply_nested() {
    // for: +1, if: +1+1, if: +1+2
    let source = "\
def f():
    for x in xs:
        if x > 0:
            if x < 10:
                pass
";
    assert_eq!(cognitive("cog_deep", source), 6);
}

#[test]
fn cognitive_nested_function_not_counted() {
    let source = "\
def f():
    if x:
        pass
    def inner():
        if y:
            if z:
                pass
";
    assert_eq!(cognitive("cog_inner", source), 1);
}

#[test]
fn cognitive_match() {
    let source = "\
def f():
    match x:
        case 1:
            pass
        case 2:
            if y:
                pass
";
    // match: +1, nested if: +1+1
    assert_eq!(cognitive("cog_match", source), 3);
}

#[test]
fn cognitive_with_nests() {
    let source = "\
def f():
    with a:
        if x:
            pass
";
    assert_eq!(cognitive("cog_with", source), 2);
}

#[test]
fn cognitive_try_clauses() {
    // except: +1 with its body one deeper; else and finally at the same depth.
    let source = "\
def f():
    try:
        if a:
            pass
    except E:
        if b:
            pass
    else:
        if c:
            pass
    finally:
        if d:
            pass
";
    assert_eq!(cognitive("cog_try_clauses", source), 1 + 1 + 2 + 1 + 1);
}

#[test]
fn cognitive_loop_else() {
    let source = "\
def f():
    for x in xs:
        pass
    else:
        if y:
            pass
";
    assert_eq!(cognitive("cog_loop_else", source), 1 + 2);
}

#[test]
fn cognitive_expressions_in_calls_and_lambdas() {
    // Positional arguments are scored, keyword arguments are not.
    assert_eq!(
        cognitive("cog_call_args", "def f():\n    g(a or b, k=c or d)\n"),
        1
    );
    // A lambda body nests one deeper: ternary +1+1.
    assert_eq!(
        cognitive("cog_lambda", "def f():\n    g = lambda: 1 if a else 2\n"),
        2
    );
    // A ternary nests its branches.
    assert_eq!(
        cognitive(
            "cog_nested_ternary",
            "def f():\n    return (1 if a else (2 if b else 3))\n"
        ),
        1 + 2
    );
    // Conditions inside comprehensions and comparisons are not scored.
    assert_eq!(
        cognitive(
            "cog_comp",
            "def f():\n    return [x for x in y if a and b]\n"
        ),
        0
    );
    assert_eq!(cognitive("cog_tuple", "def f():\n    return a or b, c\n"), 0);
}

#[test]
fn cognitive_only_statement_values_are_scored() {
    // Expressions in `for` iterables, `with` items, `raise` and `assert`
    // are not scored; `if` and `while` conditions are.
    let source = "\
def f():
    for x in (a or b):
        pass
    assert a and b
    raise E(a or b)
";
    assert_eq!(cognitive("cog_unscored", source), 1);
    assert_eq!(
        cognitive("cog_cond", "def f():\n    while a and b:\n        pass\n"),
        2
    );
}

// Calls.

#[test]
fn calls_simple_and_method() {
    assert_eq!(calls("call_simple", "def f():\n    foo()\n"), ["foo"]);
    assert_eq!(
        calls("call_method", "def f():\n    obj.method()\n"),
        ["obj.method"]
    );
    assert_eq!(calls("call_chain", "def f():\n    a.b.c()\n"), ["a.b.c"]);
}

#[test]
fn calls_self_method() {
    assert_eq!(
        calls("call_self", "def f(self):\n    self.bar()\n"),
        ["Self.bar"]
    );
    assert_eq!(
        calls("call_self_attr", "def f(self):\n    self.x.bar()\n"),
        ["self.x.bar"]
    );
}

#[test]
fn calls_none() {
    assert!(
        calls("call_none", "def f():\n    x = 1\n    return x\n").is_empty()
    );
}

#[test]
fn calls_in_order_deduplicated() {
    assert_eq!(
        calls(
            "call_order",
            "def f():\n    foo()\n    bar()\n    baz()\n    foo()\n"
        ),
        ["foo", "bar", "baz"]
    );
}

#[test]
fn calls_in_statements() {
    let source = "\
def f():
    if check():
        do_something()
    elif other():
        pass
    else:
        fallback()
    for x in get_items():
        process(x)
    while more():
        step()
    try:
        risky()
    except Exception:
        handle()
    finally:
        cleanup()
    with open('file') as fh, lock():
        fh.read()
    match subject():
        case 1:
            on_one()
    x = y = make_thing()
    x += grow()
    z: int = typed()
    assert valid(), message()
    raise Error() from cause()
    return compute(x)
";
    assert_eq!(
        calls("call_statements", source),
        [
            "check",
            "do_something",
            "other",
            "fallback",
            "get_items",
            "process",
            "more",
            "step",
            "risky",
            "handle",
            "cleanup",
            "open",
            "lock",
            "fh.read",
            "subject",
            "on_one",
            "make_thing",
            "grow",
            "typed",
            "valid",
            "message",
            "Error",
            "compute",
        ]
    );
}

#[test]
fn calls_in_expressions() {
    let source = "\
def f():
    a(b(), *c(), k=d())
    e().g()
    super().h()
    x = [i(), {j(): l(), **m()}, (n(), o())]
    y = p() if q() else r()
    z = s() + -t() < u() and not v()
    w = arr[idx()].attr()
    await aw()
    yield yi()
    (paren)()
    v = [comp() for _ in it()]
    f2 = lambda: lam()
    s2 = f'{fs()}'
";
    assert_eq!(
        calls("call_expressions", source),
        [
            "a", "b", "c", "e", "super", "i", "j", "l", "m", "n", "o", "q",
            "p", "r", "s", "t", "u", "v", "idx", "aw", "yi", "paren",
        ]
    );
}

#[test]
fn calls_not_from_nested_definitions() {
    let source = "\
def f():
    foo()
    def inner():
        bar()
    class K:
        baz()
";
    assert_eq!(calls("call_nested", source), ["foo"]);
}
