# CLI Reference

## Global Options

| Option | Description |
|--------|-------------|
| `--root <DIR>` | Project root. Default: the nearest folder, from the current directory up, that holds `.git` |
| `-h, --help` | Print help |
| `-V, --version` | Print version |

## Commands

### check

Run analysis and display metrics.

```bash
mdlr check [target] [-k <count>] [--pretty] [--format <format>] [-A] [-f <dir>] [-q] [--timing] [--cov <path>]...
```

| Option | Default | Description |
|--------|---------|-------------|
| `target` | `.` | Path (file/directory) or fully qualified symbol ID to analyze |
| `-k` | `10` | Max rows to show, worst first across all metrics (-1 for all). Text output only |
| `--pretty` | false | Pretty print as aligned table |
| `--format` | `text` | Output format: `text` or `json` |
| `-A, --all` | false | Analyze all files even when on a branch |
| `-f, --filter` | - | Scope analysis to a specific directory (combines with diff/all mode) |
| `-q, --quiet` | false | Suppress progress display (progress is shown by default when stderr is a TTY) |
| `--timing` | false | Print how long each phase took |
| `--cov <PATH>` | - | LCOV coverage file to overlay onto changed files. Repeatable: pass `--cov` once per file and they are merged. Adds two metrics: `line_cov` (per-function %) and `uncov_branches` (per-function untaken-branch count, only when the lcov has BRDA records). In text output, also ranks the least-covered unit first within each metric's severity bucket (`--format json` ordering is unchanged) — see [line coverage](../metrics/line-coverage.md#effect-on-ranking) and [uncovered branches](../metrics/uncov-branches.md). |

By default, `check` runs in **diff mode**, picking one of three scopes by precedence:

1. **Dirty working tree** — any uncommitted source change vs HEAD (staged, unstaged, or untracked) scopes output to the *units* those edits touch. This supports the edit → `mdlr check` → commit loop: you see only what your edit did.
2. **Clean tree on a branch** — output scopes to the units changed since the merge-base with main/master.
3. **Clean tree on main/master** — the whole project.

A unit is in scope when any changed line falls within its span — parents included, so editing a method also puts its impl/struct in scope. Doc-only edits (e.g. README) don't count as dirty. Every run prints a one-line scope header (e.g. `scope: uncommitted changes (3 units in 2 files)`) in both text and JSON output, since the scope switches silently on git state.

Diff mode only filters what is *displayed*: metrics are always computed over the full project graph, so the caller count behind `function_size`'s low side includes callers everywhere. Use `-A` to force analyzing (and displaying) everything. Use `-f` to scope metrics to a specific directory — this works in both diff and all modes.

Running `check` parses every source file from scratch; nothing is cached.

It reports `function_size`, `cognitive` and `duplication_pct`, plus `line_cov` and `uncov_branches` with `--cov`. Text output is one row per finding: metric, symbol, value and bucket. Rows are sorted by bucket, worst first, and `-k` keeps the first k; they are then grouped by metric. JSON output has every metric's full distribution with max, mean and p90, and ignores `-k`. See [Metrics overview](../metrics/overview.md).

**Examples:**

```bash
# Analyze (units touched by uncommitted changes if the tree is dirty;
# units changed on the branch if clean; whole project on clean main/master)
mdlr check

# Force all files even when on a branch
mdlr check -A

# Analyze specific directory
mdlr check ./src/metrics

# Analyze specific file
mdlr check ./src/main.rs

# Analyze a specific function
mdlr check "mdlr::check::handle_check"

# Analyze a method
mdlr check "mdlr::project::Project::extract"

# Analyze a struct
mdlr check "mdlr::project::Project"

# Scope to a directory (all mode)
mdlr check -A -f src/metrics

# Scope to a directory (diff mode on branches)
mdlr check -f src/metrics

# Show all opportunities (not just top 10)
mdlr check -k -1

# Pretty-printed table output
mdlr check --pretty

# JSON output for scripting
mdlr check --format json

# Overlay coverage from one LCOV file
mdlr check --cov target/llvm-cov/lcov.info

# Merge multiple LCOV files (e.g. frontend + backend)
mdlr check --cov frontend/coverage/lcov.info --cov backend/lcov.info
```

---

### impact

Trace the callers of changed units up to the units nothing calls, so a reviewer sees every area a change can reach.

```bash
mdlr impact [target] [--format <format>] [-q]
```

| Option | Default | Description |
|--------|---------|-------------|
| `target` | - | Symbol ID, file, or directory to trace. Without it, traces the Changed Units of the diff (same scope rules as `check`) |
| `--format` | `text` | Output format: `text` or `json` |
| `-q, --quiet` | false | Suppress progress display |

Without a target, `impact` uses the same diff scope as `check`: uncommitted changes on a dirty tree, the branch diff on a clean branch. On a clean main/master there is nothing to trace, so pass a target.

Starting from the changed functions and methods, `impact` walks call edges from callee to caller until it reaches units with no callers in the graph. Each such unit is the **root** of one **area**. For each area the output gives:

| Field | Description |
|-------|-------------|
| `root` | The unit with no callers: an entry point, or a unit called in a way the graph can't see |
| `file` | The root's file |
| `in_diff` | The root's file is part of the change. Areas with `in_diff: false` are listed first: they are the ones most likely to be unexpected |
| `chain` | Shortest call chain from the root down to a changed unit |
| `reaches` | Every changed unit this root reaches |

`gaps` lists units whose callers or users the graph may be missing:

| Reason | Meaning |
|--------|---------|
| method with no callers | The method is a root. It may be called through a trait or dynamic dispatch, so its real callers are not traced |
| extraction was incomplete | The extractor could not fully analyze the unit, so its calls may be missing |
| struct | The struct is in the change. Code that uses the type without calling its methods is not traced |

`graph` holds the full affected subgraph: every reached unit with its `depth` (call hops from the nearest changed unit) and the call edges between them.

Known limits: mdlr reads syntax only, so calls that need type information or run through dynamic dispatch can be missing, TypeScript and Python calls are matched by name, and some Swift methods are too. Code under `#[cfg(test)]` is not traced. Calls matched by name only match units in the same language. See [languages](languages.md) for what each language resolves.

**Examples:**

```bash
# Trace the current diff
mdlr impact

# Trace one symbol, or every unit in a file
mdlr impact "mdlr::check::CheckContext::new"
mdlr impact src/check.rs

# JSON for agents
mdlr impact --format json
```

**Text output:**

```
scope: symbol mdlr::check::CheckContext::new

1 changed unit(s) reach 1 area(s). Areas outside the diff are listed first.

mdlr::main  [crates/mdlr/src/main.rs]
  mdlr::main
  → mdlr::check::handle_check
  → mdlr::check::CheckContext::new
```

**JSON output** (`graph` shortened):

```json
{
  "scope": "symbol mdlr::check::CheckContext::new",
  "changed": ["mdlr::check::CheckContext::new"],
  "areas": [
    {
      "root": "mdlr::main",
      "file": "crates/mdlr/src/main.rs",
      "in_diff": false,
      "chain": ["mdlr::main", "mdlr::check::handle_check", "mdlr::check::CheckContext::new"],
      "reaches": ["mdlr::check::CheckContext::new"]
    }
  ],
  "gaps": [],
  "graph": {
    "nodes": [
      {"id": "mdlr::check::CheckContext::new", "file": "crates/mdlr/src/check.rs", "depth": 0},
      {"id": "mdlr::check::handle_check", "file": "crates/mdlr/src/check.rs", "depth": 1},
      {"id": "mdlr::impact::handle_impact", "file": "crates/mdlr/src/impact/mod.rs", "depth": 1},
      {"id": "mdlr::main", "file": "crates/mdlr/src/main.rs", "depth": 2}
    ],
    "edges": [
      {"from": "mdlr::check::handle_check", "to": "mdlr::check::CheckContext::new"},
      {"from": "mdlr::impact::handle_impact", "to": "mdlr::check::CheckContext::new"}
    ]
  }
}
```

---

### ls

List symbols (units) in a file or directory.

```bash
mdlr ls [path] [--kind <kind>] [--format <format>]
```

| Option | Default | Description |
|--------|---------|-------------|
| `path` | `.` | Directory or file to list symbols from |
| `--kind` | - | Filter by unit kind: `function`, `method`, `struct` |
| `--format` | `text` | Output format: `text` or `json` |

**Examples:**

```bash
# List all symbols in current directory
mdlr ls

# List only functions
mdlr ls --kind function

# List symbols from specific directory
mdlr ls ./src

# JSON output for scripting
mdlr ls --format json
```

**Output columns:**

| Column | Description |
|--------|-------------|
| ID | Unique symbol identifier |
| Kind | Type of unit (Function, Struct, etc.) |
| File | Source file path |
| Start-End | Line number range |

---

### get

Get the content of a symbol.

```bash
mdlr get <symbol> [--format <format>]
```

| Option | Default | Description |
|--------|---------|-------------|
| `symbol` | required | Symbol ID to retrieve (from `mdlr ls`) |
| `--format` | `text` | Output format: `text` or `json` |

**Examples:**

```bash
# Get a function's source code
mdlr get compute

# Get symbol as JSON
mdlr get compute --format json
```

---

### metrics

List the metrics `check` reports, or show one metric's description and thresholds. Metrics turned off in `disabled_metrics` are marked `(disabled)`.

```bash
mdlr metrics ls
mdlr metrics get duplication_pct
```

---

### prompt

Print the markdown brief that tells a coding agent how to run `check`, work the list and verify its changes with `impact`.

```bash
mdlr prompt
```

---

### ignore

Stop reporting one metric for one symbol. Ignores are saved in `.mdlr/ignores.json`. The command only runs from an interactive terminal, so an agent cannot silence its own findings.

```bash
mdlr ignore <metric> <symbol> [--remove]
mdlr ignore --list
```

| Option | Description |
|--------|-------------|
| `metric` | `function_size`, `cognitive` or `duplication_pct` |
| `symbol` | Symbol ID, as `check` prints it |
| `--remove` | Remove the ignore instead of adding it |
| `--list` | List all ignores |
