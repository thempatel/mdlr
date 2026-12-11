# Configuration

mdlr supports optional configuration through a YAML file at `.mdlr/config.yaml`. The config file is searched recursively up from the current working directory, similar to `.gitignore`.

## File Location

Place your config file at `.mdlr/config.yaml` in your project root or any parent directory. mdlr searches upward from the current directory until it finds a config file or reaches the filesystem root.

```
project/
├── .mdlr/
│   └── config.yaml    # Config found here
├── src/
│   └── lib.rs
└── Cargo.toml
```

## Configuration Options

### Thresholds

Configure thresholds for each metric. Values below a threshold receive that bucket label. Values at or above the `poor` threshold are labeled `critical`.

```yaml
thresholds:
  # function_size is two-sided: both extremes are bad. The high block is
  # higher-is-worse; the low block is lower-is-worse and only applies to
  # functions with exactly one visible caller. The flat form
  # (excellent/good/fair/poor directly under function_size) is also
  # accepted and configures the high side.
  function_size:
    low:
      excellent: 5  # >= 5 lines is fine
      good: 4
      fair: 3
      poor: 1       # <= 2 lines is poor; critical unreachable by default
    high:
      excellent: 20
      good: 50
      fair: 100
      poor: 200

  cognitive:
    excellent: 5
    good: 10
    fair: 15
    poor: 25

  duplication_pct:
    excellent: 3
    good: 5
    fair: 10
    poor: 20

  # Coverage metrics (only emitted when --cov is passed).
  # line_cov is lower-is-worse: each field is the LOW boundary of that bucket.
  line_cov:
    excellent: 90
    good: 80
    fair: 70
    poor: 60

  uncov_branches:
    excellent: 1
    good: 3
    fair: 6
    poor: 10
```

Keys that do not name one of these metrics are ignored.

### Copy-Paste Detection

```yaml
cpd:
  min_tokens: 50
```

`min_tokens` is the fewest tokens a copied block must have to count, and the fewest of its tokens a unit must hold to be charged for it. See [Duplication](../metrics/duplication.md).

### Disabling Metrics

List metric names under `disabled_metrics` to suppress them from `mdlr check` output (text rows, JSON fields, and the per-symbol view):

```yaml
disabled_metrics:
  - uncov_branches
```

Use the canonical metric names shown by `mdlr metrics ls` — `function_size`, `cognitive`, `duplication_pct`, `line_cov`, `uncov_branches`.

Behavior:

- **Output-control, not compute-control.** A disabled metric is omitted from output, but `function_size` and `cognitive` share one computation pass, so disabling one saves no work. Copy detection is skipped when `duplication_pct` is disabled, and coverage parsing is skipped when both `line_cov` and `uncov_branches` are disabled.
- **Composite JSON objects** (`complexity`, `coverage`) drop only the disabled sub-fields, and are omitted entirely when all their metrics are disabled.
- **Unknown names** are reported as a warning on stderr and ignored — a typo leaves the metric enabled, so check the warning.
- `mdlr metrics ls` and `mdlr metrics get <name>` annotate disabled metrics with `(disabled)`.

## Default Thresholds

The default thresholds are based on empirical observations of healthy codebases:

### Complexity Metrics

| Metric | Excellent | Good | Fair | Poor | Critical |
|--------|-----------|------|------|------|----------|
| function_size (high side) | < 20 | < 50 | < 100 | < 200 | >= 200 |
| function_size (low side) | >= 5 | 4 | 3 | <= 2 | unreachable |
| cognitive | < 5 | < 10 | < 15 | < 25 | >= 25 |
| duplication_pct | < 3 | < 5 | < 10 | < 20 | >= 20 |

`function_size` is two-sided — a value gets the worse of its two side buckets. The low side only applies to functions with exactly one visible caller; see [Function Size](../metrics/function-size.md) for details.

### Coverage Metrics

Emitted only when `--cov <lcov>` is passed to `mdlr check`. `line_cov` is **lower-is-worse**: each threshold is the low boundary of that bucket (e.g. value >= 90 is excellent, value < 60 is critical).

| Metric | Excellent | Good | Fair | Poor | Critical |
|--------|-----------|------|------|------|----------|
| line_cov | >= 90 | >= 80 | >= 70 | >= 60 | < 60 |
| uncov_branches | < 1 | < 3 | < 6 | < 10 | >= 10 |

## Example Configuration

```yaml
# Stricter thresholds for a mature codebase
thresholds:
  function_size:
    high:
      excellent: 15
      good: 30
      fair: 60
      poor: 120

  cognitive:
    excellent: 4
    good: 8
    fair: 12
    poor: 20
```

## Partial Configuration

You only need to specify the values you want to override. All unspecified values use defaults:

```yaml
# Only override cognitive thresholds
thresholds:
  cognitive:
    excellent: 3
    good: 8
    fair: 12
    poor: 18
```
