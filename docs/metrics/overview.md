# Metrics Overview

mdlr computes per-function metrics that point at the functions most worth cleaning up next.

## Available Metrics

### Complexity Metrics

| Metric | Description |
|--------|-------------|
| [Function Size](function-size.md) | Lines of code per function; tiny single-caller functions are flagged too |
| [Cognitive Complexity](cognitive-complexity.md) | Nesting-aware complexity that penalizes deeply nested code |

### Coverage Metrics

Computed when `mdlr check --cov <file>` is run with an LCOV coverage file.

| Metric | Description |
|--------|-------------|
| [Line Coverage](line-coverage.md) | Per-function % of attributed DA lines that ran at least once |
| [Uncovered Branches](uncov-branches.md) | Per-function count of BRDA records that were never taken |

## How Metrics Are Computed

1. **Graph extraction**: Source files are parsed using the relevant compiler for that language to identify code units (functions, structs, traits, etc.)

2. **Edge detection**: Relationships between units are identified (calls, reads, writes)

3. **Metric computation**: Function size and cognitive complexity come from each unit; the call graph supplies the caller count that `function_size`'s low side reads

## Using Metrics

Metrics are most useful when:

- **Identifying hotspots**: Which functions are the largest or hardest to follow?
- **Guiding refactoring**: Which functions should be split, simplified, or inlined first?

## Bucket Labels

Every metric value is paired with one of five buckets so you can quickly assess severity without remembering the raw thresholds:

| Bucket | Meaning |
|--------|---------|
| excellent | Well within healthy range |
| good | Healthy, no action needed |
| fair | Acceptable, consider monitoring |
| poor | Action recommended |
| critical | Requires attention |

Thresholds for each bucket are tunable per metric — see [Configuration](../reference/config.md).

## Tracking Trends Over Time

For a longitudinal view of code health, append a JSON snapshot on a regular cadence:

```bash
# Weekly snapshot
mdlr check -A --format json >> metrics-history.jsonl
```

Watch for:

- `complexity.size.p90` creeping upward (functions growing)
- `complexity.cognitive.max` increasing (deeply nested logic appearing)
