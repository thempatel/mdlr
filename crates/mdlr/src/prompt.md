# Auto-Improve

Use mdlr to identify and improve modularity issues in the codebase.

## mdlr Reference

### Quick Start

```bash
# Analyze codebase. Scope picks itself from git state and is announced by a
# "scope:" header line: units touched by uncommitted changes if the working
# tree is dirty; units changed vs main/master if on a clean branch; the whole
# project on clean main/master. Typical loop: edit -> mdlr check -> commit.
mdlr check

# Force all files even when on a branch
mdlr check -A

# Analyze specific directory or file
mdlr check src/metrics
mdlr check src/main.rs

# Scope to a folder (combines with diff/all mode)
mdlr check -f src/metrics
mdlr check -A -f src/metrics

# Analyze a specific symbol by fully qualified crate name
mdlr check "mdlr::handle_check"
mdlr check "mdlr::cache::store::CacheStore"

# Show more results per metric
mdlr check -k 10

# Pretty print as aligned table
mdlr check --pretty

# Overlay test coverage from an LCOV file (adds line_cov + uncov_branches metrics)
mdlr check --cov target/llvm-cov/lcov.info

# Merge multiple LCOV files (e.g. frontend + backend monorepo)
mdlr check --cov frontend/lcov.info --cov backend/lcov.info

# Trace every area a change can reach (callers walked up to entry points)
mdlr impact
mdlr impact "mdlr::handle_check"
mdlr impact --format json

# List available metrics and their meanings
mdlr metrics ls

# Get details about a specific metric including thresholds
mdlr metrics get cyclomatic
```

### Key Metrics

- **fan_out**: Dependencies a unit has. High = too many responsibilities — but only flagged when the unit also has real internal complexity. A high-fan_out unit whose cyclomatic and cognitive are both low is a *Delegator* (it just forwards to many callees, usually fine) and is omitted from the listing; inspect it directly with `mdlr check <symbol>` if needed
- **fan_in**: Units depending on this. Very high = potential bottleneck
- **function_size**: Lines of code in a function. Two-sided: high = hard to understand/test (split it); low (1-2 lines, flagged only when the function has exactly one caller) = a pass-through adding indirection without abstraction (inline it into its caller). Tiny functions with zero or multiple callers are never flagged — do not inline trait-required methods, public API accessors, or shared helpers
- **inlined_size**: Lines a unit would have if every same-file helper only it calls were folded back in. Catches the one move function_size rewards but the code does not: pushing lines out of a large unit into helpers nothing else calls improves every function_size row without deleting a line. Only listed when the unit absorbs at least `inlined.min_exclusive_fanout` direct helpers nothing else calls (default 3; raise it to 4 for only the widest cases, lower it to 2 to widen the net) AND its own function_size is still below `fair` — a chain of single-caller steps or an already-large unit is omitted. High = the split was cosmetic; fix by deleting code, giving the helpers other callers, or moving them to their own module — NOT by splitting further
- **file_loc**: Lines of code in a file. High = hard to navigate/maintain
- **cyclomatic**: Branch complexity. High = hard to test/maintain — but a high-cyclomatic unit whose cognitive stays low is a *Dispatcher* (flat breadth: one match/switch arm per variant, not nested logic) and is omitted from the listing; inspect it directly with `mdlr check <symbol>` if needed
- **params**: Parameter count. High = doing too much / needs a parameter object — but a high-param unit whose cyclomatic AND cognitive both stay low has a *wide signature* of passive inputs (threaded context, injected dependencies, CLI flags, object-construction fields), not a behavioral-knob explosion, and is omitted from the listing; inspect it directly with `mdlr check <symbol>` if needed
- **cognitive**: Nesting-aware complexity. High = hard to understand (penalizes deep nesting)
- **lcom**: Lack of cohesion. High = struct should be split
- **methods_per_struct**: Methods in a struct. High = too many responsibilities
- **duplication_pct**: % of a unit's lines that are copy-pasted (attributed to the innermost containing unit). High = extract a shared abstraction
- **line_cov** (only with `--cov`): Per-function test coverage %. LOW = untested (lower is worse)
- **uncov_branches** (only with `--cov` + BRDA): Per-function untaken branches. High = unexercised code paths

## Steps

1. Run all unit tests.
   - **Optional**: run the test suite in coverage mode (e.g. `cargo llvm-cov --lcov --output-path lcov.info`, `coverage run --branch` + `coverage lcov`, `c8 --reporter=lcov`) and pass the resulting LCOV file to `mdlr check --cov <path>` in the next step. This adds `line_cov` and `uncov_branches` to the metrics output, and in text output ranks the least-covered unit first within each metric's severity bucket, so under-tested hot-spots reach the top of the list.
2. Run `mdlr check` to identify modularity issues (add `--cov lcov.info` if you generated coverage in step 1)
3. Focus on high-value opportunities (top of each metric)
4. Drill down with `mdlr check <symbol>` to get metrics for a specific unit
5. Create a plan and consider alternatives before making changes
6. Follow the plan to make the suggested improvements to the codebase
7. Run `mdlr impact` and review every area it lists. For each area, write one line saying why your change reaches it, and say so plainly when you did not expect an area to be affected — then check that code. Also check each entry under `Gaps`: the graph cannot see all of their callers, so search for them yourself
8. Ensure all existing tests continue to pass by running `cargo test`
9. Update or add tests as needed to cover your changes
10. If you add a new metric, CLI command, or language support, update the relevant documentation as specified in CLAUDE.md
11. **Commit your changes** (see Final Step below)

## Important: Choose the Best Fix

When fixing a modularity issue, there are often multiple valid approaches. Think critically about which solution produces the cleanest result:

- **Splitting**: Extract part of a function/struct into a helper. Good when there's a clear sub-responsibility.
- **Restructuring**: Redesign the approach so the complexity isn't needed. Often the best solution.
- **Consolidating**: Sometimes code is scattered and should be unified before being split differently.

For example, a large function might be fixed by:
1. Extracting helpers (reduces size but adds indirection)
2. Using a different algorithm that's inherently simpler
3. Moving some logic to callers where it belongs
4. Introducing a data structure that eliminates branching

Pick the approach that results in the cleanest, most maintainable code—not just the one that lowers the metric fastest.
