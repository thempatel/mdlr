# Modular (`mdlr`)

`mdlr` is a feedback tool that helps coding agents write less slop. Over many edit cylces, agents tend to write code that is incoherent, difficult to read, and bloated with
tests that are tautological or mock out the actual functionality that needs to be tested.

`mdlr` scans the codebase and hands coding agents a ranked list of the worst offenders — concrete, named symbols with a metric and a severity bucket — so it knows exactly what to clean up next. The loop is: make a batch of edits, run `mdlr check`, fix the top of the list, run it again, and repeat until satisfactory.

Supports Rust, Python, TypeScript, Go, and Swift and uses standard meatures of software "quality" alongside code coverage.

**Caveat**: This tool makes no claims on its ability to help agents write archictecturally sound code. The goal is to help agents write clean code so that it is easier for humans to read and get up to speed.

## Installation

`mdlr` is distributed as a Homebrew **cask** (macOS only):

```bash
brew install --cask thempatel/tap/mdlr
```

To upgrade later, refresh the tap first — Homebrew won't see a new release until
its cached tap clone is updated:

```bash
brew update
brew upgrade --cask mdlr
```

Linux users download a tarball from the [latest GitHub Release](https://github.com/thempatel/mdlr/releases/latest)
(Homebrew casks are macOS-only). Each tarball contains the single `mdlr` binary.

| OS    | Arch   | libc  | Install                                   |
| ----- | ------ | ----- | ----------------------------------------- |
| macOS | arm64  | —     | `brew install --cask thempatel/tap/mdlr`  |
| macOS | x86_64 | —     | `brew install --cask thempatel/tap/mdlr`  |
| Linux | x86_64 | glibc | `mdlr_<ver>_linux_amd64.tar.gz`           |
| Linux | arm64  | glibc | `mdlr_<ver>_linux_arm64.tar.gz`           |
| Linux | x86_64 | musl  | `mdlr_<ver>_linux_amd64_musl.tar.gz` (Alpine / distroless) |
| Linux | arm64  | musl  | `mdlr_<ver>_linux_arm64_musl.tar.gz` (Alpine / distroless) |

## Quick Start

`mdlr` is built for coding agents. To kick off an improvement pass, tell your agent:

> Run `mdlr prompt` and follow the instructions.

`mdlr prompt` prints a markdown brief that walks the agent through running `mdlr check`, reading the ranked output, picking the worst offenders, and verifying its fixes. The agent works the list from there — you just review the diffs.

On a feature branch `mdlr check` analyzes only the files you've changed vs. `main`. On `main`/`master` it analyzes the whole repo. Every run parses all source files from scratch (with tree-sitter, in parallel), so there is no cache to keep in sync.

If you want to see what the agent will be working with, run it yourself:

```
$ mdlr check -k 6 --pretty crates/mdlr-extract/src/lang/rust
scope: path /path/to/mdlr/crates/mdlr-extract/src/lang/rust
metric     symbol                                            value  bucket
cognitive  mdlr_extract::lang::rust::cognitive::walk_expr    49     critical
cognitive  mdlr_extract::lang::rust::project::Project::new   40     critical
cognitive  mdlr_extract::lang::rust::cargo::package_targets  37     critical
cognitive  mdlr_extract::lang::rust::macros::match_one       35     critical
cognitive  mdlr_extract::lang::rust::macros::transcribe      33     critical
cognitive  mdlr_extract::lang::rust::calls::generics         30     critical
```

Each row is a refactor candidate: the metric that flagged it, the fully-qualified symbol, the measured value, and a severity bucket.

### Common flags

```bash
# Force analysis of all files (override the branch-only default)
mdlr check -A

# Scope to a directory or single file
mdlr check src/metrics
mdlr check src/main.rs

# Limit a full-repo run to a sub-tree
mdlr check -A -f src/metrics

# Drill into a specific symbol
mdlr check "mdlr::check::handle_check"

# Show more results per metric (default 10)
mdlr check -k 25

# Overlay test coverage from an LCOV file — adds line_cov and uncov_branches
mdlr check --cov target/llvm-cov/lcov.info

# Merge coverage from multiple LCOV files (monorepo with frontend + backend)
mdlr check --cov frontend/lcov.info --cov backend/lcov.info
```

### Exploring metrics and symbols

```bash
# List every metric with a one-line description
mdlr metrics ls

# Get details and threshold buckets for a single metric
mdlr metrics get cognitive

# List symbols in a file or directory
mdlr ls src/metrics

# Print the source of one symbol
mdlr get "mdlr::check::handle_check"
```

### The `.mdlr/` folder

`.mdlr/` at the project root holds your settings: `config.yaml` (see below) and `ignores.json` (written by `mdlr ignore`). Commit it so everyone gets the same thresholds and ignores. `mdlr` writes nothing else there; a `.mdlr/cache/` folder left by older versions can be deleted.

## Configuration

Defaults are tuned for typical codebases. If you want stricter or looser thresholds, drop a `.mdlr/config.yaml` in your project root and override just the values you care about — everything else keeps its default.

```yaml
thresholds:
  # Stricter function-size budget than the default 20/50/100/200
  # (flat form configures the high side; function_size is two-sided,
  # see docs/metrics/function-size.md)
  function_size:
    excellent: 15
    good: 40
    fair: 80
    poor: 150

  # Looser cognitive threshold for a codebase with lots of parsers
  cognitive:
    excellent: 8
    good: 15
    fair: 25
    poor: 40
```

Each field is the upper bound of its bucket — a value below `excellent` is "excellent", at or above `poor` is "critical". Lower-is-worse metrics like `line_cov` invert this (the field is the *low* boundary of each bucket). `function_size` is two-sided — too small is also flagged (for single-caller functions); it takes `low:`/`high:` blocks to configure both sides.

Metrics can be turned off via a top level `disabled_metrics` stanza.

```yaml
disabled_metrics:
  - uncov_branches
```

Use the canonical names from `mdlr metrics ls`. See [Configuration](reference/config.md) for the full schema covering every metric.

## Documentation

### Metrics

- [Overview](metrics/overview.md) — summary of every metric and bucket labels
- [Function Size](metrics/function-size.md) — lines per function, plus tiny single-caller pass-throughs
- [Duplication](metrics/duplication.md) — share of a unit's lines copied elsewhere in the project
- [Cognitive Complexity](metrics/cognitive-complexity.md) — nesting-aware complexity metric
- [Line Coverage](metrics/line-coverage.md) — per-function test coverage from LCOV
- [Uncovered Branches](metrics/uncov-branches.md) — per-function untaken branches from LCOV

### Reference

- [CLI Commands](reference/cli.md)
- [Languages](reference/languages.md)
- [Configuration](reference/config.md)
- [Releasing](reference/releasing.md)

## License

MIT
