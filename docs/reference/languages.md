# Languages

mdlr parses Rust, TypeScript/JavaScript, Python, Go and Swift with [tree-sitter](https://tree-sitter.github.io/). It reads syntax only: there's no compiler, no type checker and no cache. Every run parses all source files that git doesn't ignore, in parallel, and skips hidden files and folders.

Each language gives mdlr three things per unit (function, method, struct/class):

- **span**: start and end lines, for `function_size`, `duplication_pct` and coverage
- **cognitive complexity**
- **calls**: written as unit ids where the syntax identifies the target. The rest are matched by name to units of the same language (see [Calls matched by name](#calls-matched-by-name)). `function_size` and `mdlr impact` read the resulting call graph.

Every file also gives its tokens, the leaves of its syntax tree, which `duplication_pct` compares to find copies. See [Duplication](../metrics/duplication.md).

## Summary

| Language | Extensions | Unit id | Calls resolved from syntax |
| --- | --- | --- | --- |
| Rust | `.rs` | `crate::module::Type::method` | paths, `use` imports, `self`/`Self`, typed receivers, project macros |
| TypeScript/JS | `.ts`, `.tsx`, `.js`, `.jsx` | `path/file.ts::Class::method` | none; matched by name |
| Python | `.py`, `.pyi` | `pkg.module::Class.method` | none; matched by name |
| Go | `.go` | `dir/file.go::Type::Method` | same package, imports, typed receivers |
| Swift | `.swift` | `dir/file.swift::Type::method(label:)` | whole project, typed receivers, argument labels |

## Rust

**Which files:** the module tree of every crate in the Cargo workspace. mdlr reads each `Cargo.toml` for crate names and targets (lib, bins, `tests/`, `examples/`, `benches/`, `build.rs`), then follows `mod` declarations, including `#[path]`. Files that no module tree reaches are skipped, and so are folders reached only through a symlink.

**`#[cfg]`:**
- Conditions are evaluated for the machine mdlr runs on.
- Every cargo feature is treated as on.
- `test` is treated as off, so `#[cfg(test)]` code is not analyzed and `mdlr impact` doesn't trace it.
- Code for other platforms is skipped.

**Units:** free functions, structs, and the functions of `impl` blocks. A function of an `impl` on a project struct, enum or union is a method with that type as parent; enums and unions are not units themselves. Items inside function bodies, trait default methods, and items produced by macros are not units.

**Calls resolved:**
- **Paths:** `f()`, `m::f()`, `Type::f()`, `Self::f()`, `Trait::f()`, and `crate::`/`self::`/`super::` paths. They go through the module's items and `use` declarations, including groups and aliases, and renamed Cargo dependencies.
- **Functions used as values:** e.g. `.map(helper)`.
- **Method calls with a known receiver type:** `self`, typed parameters and `let`s, fields, pattern bindings, and calls whose return type is written down. When the type is a type parameter or `impl`/`dyn Trait`, the call goes to the trait's method.
- **Macros:** the project's `macro_rules!` macros and `cfg_if!` are expanded. Inside other macros (`format!`, `assert!`, ...), only free-function calls are found.

**Not resolved:**
- Method calls whose receiver type would need inference, or comes from std or another crate.
- Methods of impls of traits from outside the project (`Display::fmt`).
- Calls through glob imports.

## TypeScript / JavaScript

**Which files:** all of them. `.ts` uses the TypeScript grammar; `.tsx`, `.js` and `.jsx` use the TSX grammar.

**Units:**
- Function declarations, and functions or arrows assigned to a variable.
- Default exports.
- Classes (as structs) and their methods. Getters and setters are named `get_<name>` and `set_<name>`.
- Overload signatures fold into the implementation.

Callbacks, object-literal methods and class fields holding arrows are not units.

**Calls:** written as the source names them: `helper`, `this.save`, `console.log`, `Map` for `new Map()`. A call inside a callback or another nested function belongs to the enclosing unit, unless that function is a unit itself. A callback's complexity is not counted toward any unit.

## Python

**Which files:** all of them except under `__pycache__`, `.venv`, `venv`, `.tox`, `build`, `dist`, `.eggs` and `node_modules`.

**Units:** functions and classes defined directly in a module, class or function body. Definitions under `if`, `try` and similar statements are not units, and neither are lambdas. A decorated definition starts at its first decorator. Any function inside a class is a method.

**Ids:** the module path is the file path with `.` for `/` and `__init__` dropped. For example, `pkg/core.py` gives `pkg.core::Foo.bar`.

**Calls:** written as the source names them: `os.path.join`, `self.save`. Calls in keyword arguments, comprehensions, lambdas, f-strings and decorators are not recorded.

## Go

**Which files:** what `go build ./...` from the root would compile on this machine, except:
- `_test.go` files and generated files
- `testdata/` and `vendor/`
- folders starting with `.` or `_`
- anything under a nested `go.mod`

Build constraints (`//go:build`, `_GOOS`/`_GOARCH` file suffixes) are evaluated for the machine mdlr runs on.

**Units:** functions, methods (under their receiver type, pointer or not), and top-level struct and interface types.

**Calls resolved:**
- Same-package functions, and `pkg.F()` through the file's imports, including aliases and dot imports. mdlr maps import paths to folders using `go.mod`.
- `x.M()` when the type of `x` is known: the method's own receiver, parameters, `var`, `:=` from composite literals, constructors or calls with declared result types, `range`, fields, and type switches.
- Promoted methods of embedded fields.
- Closures count toward the enclosing function.

**Not resolved:**
- Calls on values typed by a type parameter.
- Methods of interfaces.
- Calls into packages outside the module (these are dropped).

## Swift

**Which files:** all of them, tests included, except:
- anything under `Pods`, `Carthage`, `DerivedData` or `SourcePackages`
- generated files: `*.generated.swift`, `*.pb.swift`, `*.graphql.swift`

Every branch of `#if` is analyzed. Objective-C is not supported.

**Units:**
- Functions, initializers, `deinit` and subscripts, including functions nested in others. An initializer with an empty body is not a unit.
- Properties with code: computed ones (such as a SwiftUI `body`), those with `willSet`/`didSet`, and those set to a closure (`lazy var label: UILabel = { ... }()`). One unit covers all of a property's accessors.
- Classes, structs, enums, actors and protocols (as structs).

Protocol requirements, plain stored properties, enum cases, `#Preview` and top-level statements in `main.swift` are not units.

**Ids:** functions use Swift's full name, so methods that differ only in their labels stay apart:

```
App/FeedVC.swift::FeedVC::tableView(_:cellForRowAt:)
App/FeedVC.swift::FeedVC::tableView(_:didSelectRowAt:)
App/FeedView.swift::FeedView::body
```

Quote these ids in a shell. An extension's members take the extension's file and the extended type's name. When an id repeats in a file (overloads that differ only by type, `#if` branches), the later ones end in `_1`, `_2`.

**Calls resolved**, in any file of the project, with overloads picked by argument labels:
- Members of the enclosing type, its superclasses, protocols and extensions; global functions; initializers.
- `x.f()` when the type of `x` is written down: parameters, annotated variables and properties, `Foo(...)`, `Foo.shared`, `as? Foo`, `@Environment(Foo.self)`, and the declared results of functions.
- A call on a protocol goes to the method of every type that declares conformance.
- Building a type that has a `body` counts as a call of that `body`, since SwiftUI makes it. `mdlr impact` can then trace a change up through the views that show it.
- Reading a computed property, passing a function as a value, and `#selector(...)`.

**Matched by name:** when the type of `x` is unknown, `x.f()` resolves only if exactly one type in the project has an `f` with those labels. Collection methods such as `append` and `map`, and `override` methods, are never matched this way.

**Not resolved:**
- Calls that UIKit, storyboards or Combine make: delegate methods, `viewDidLoad`, `@IBAction`. These have no callers in the graph.
- Closure parameters without a written type, including `$0`, beyond the match by name above.
- Types that share a name are treated as one type; calls go to the declaration nearest the calling file.

**Syntax errors:** the grammar doesn't know some newer or rarer syntax. mdlr recovers and marks the unit as partial.

## Calls matched by name

Rust, TypeScript, Python and Go calls go through this step. Swift calls are resolved as described above.

A call that isn't already a unit id is matched by name to units of the same language. In order, mdlr tries:

1. An exact id.
2. The call's name inside the caller's file.
3. A unit with that name, preferring one in the caller's file, then one in the caller's crate or top-level path segment.

For `x.method()`, the method name alone is matched. When several units still qualify, mdlr picks one, so `x.toString()` in TypeScript may link to an unrelated `toString` method. This mostly affects TypeScript and Python, where every call is matched by name.
