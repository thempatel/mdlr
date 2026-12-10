# Function Size

Function size measures how long each function or method is, in lines from its first line to its last.

`function_size` is a **two-sided metric**: both extremes are bad. Too big is hard to understand and test; too small (a 1-2 line pass-through) adds indirection without abstraction. A value is evaluated against two threshold sets — `high` (higher-is-worse) and `low` (lower-is-worse) — and gets the worse of the two buckets.

The low side applies **only to functions with exactly one visible caller** in the call graph — the case where "inline it into the caller" is well-defined. Functions with no visible caller (trait dispatch, public API, entry points) or with several callers (shared helpers, accessors) are exempt from the low side and evaluated against the high side only. The caller count is computed over the whole loaded graph, so in diff mode it still counts callers outside the changed files.

| Statistic | Description |
|-----------|-------------|
| max | Largest function in lines |
| mean | Average function size |
| p90 | 90th percentile size |

The aggregate statistics describe the high tail; tiny flagged functions surface as individual rows.

**Default thresholds (high side, always applies):**

| Bucket | Threshold |
|--------|-----------|
| Excellent | < 20 lines |
| Good | < 50 lines |
| Fair | < 100 lines |
| Poor | < 200 lines |
| Critical | >= 200 lines |

**Default thresholds (low side, only with exactly one caller):**

| Bucket | Threshold |
|--------|-----------|
| Excellent | >= 5 lines |
| Good | 4 lines |
| Fair | 3 lines |
| Poor | <= 2 lines |

Critical is unreachable on the low side by default, so a 1-liner never outranks a god function in worst-first ordering.

## Example Output

```
$ mdlr check --pretty "mdlr_metrics::coverage::CoverageMetrics::compute"
scope: symbol mdlr_metrics::coverage::CoverageMetrics::compute
metric         symbol                                            value  bucket
cognitive      mdlr_metrics::coverage::CoverageMetrics::compute  71     critical
function_size  mdlr_metrics::coverage::CoverageMetrics::compute  128    poor
```

## Interpretation

- **High function size**: Consider breaking into smaller, focused functions
- **Low function size** (flagged only with exactly one caller): A single-caller pass-through — consider inlining it into its caller. Never inline trait-required methods, public API accessors, or shared helpers; those are already exempt from the flag

## Configuration

```yaml
thresholds:
  # Two-sided: low and high blocks. The flat form
  # (excellent/good/fair/poor) is also accepted and
  # configures the high side.
  function_size:
    low:            # lower-is-worse; only applies with exactly one caller
      excellent: 5  # >= 5 lines is fine
      good: 4
      fair: 3
      poor: 1       # <= 2 lines is poor; critical unreachable
    high:           # higher-is-worse
      excellent: 20
      good: 50
      fair: 100
      poor: 200
```

## Related Metrics

- [Cognitive Complexity](cognitive-complexity.md) — how hard a function's control flow is to follow
