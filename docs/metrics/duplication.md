# Duplication

`duplication_pct` is the share of a unit's lines that are part of a block copied elsewhere in the project, or copied into it from elsewhere. A high value means the unit's code should probably live in one shared function.

## How copies are found

1. **Tokens.** Each file's syntax tree is flattened into tokens. Comments are dropped. Every identifier becomes `$ID` and every number or string becomes `$LIT`, so a copy with renamed variables or changed constants still matches.
2. **Matching.** Every run of `cpd.min_tokens` tokens (default 50) is hashed. Runs with the same hash are compared, and each match is extended as far as the tokens keep matching. Copies are looked for across the whole project, and within a single file, whatever folder or diff `check` is limited to.
3. **Attribution.** Each copied token belongs to the smallest unit whose span holds its line. A unit is charged for a copy only when it holds at least `cpd.min_tokens` of the copy's tokens. Its value is its charged lines divided by its total lines.

The rule in step 3 keeps short look-alike functions out of the results. Suppose fifty service classes each start with the same constructor, which only calls `super()`. The copy covers each class header and constructor, but each constructor holds only about 20 of its tokens, so no constructor is flagged. A function of at least `min_tokens` tokens that really was copied is still flagged.

Lines outside every unit, such as a duplicated import block, are not counted. A comment-only line inside a copied function counts toward the function's length but not toward its copied lines, so the value can be a little under 100% for a full copy.

## Default thresholds

| Bucket | Threshold |
|--------|-----------|
| Excellent | < 3% |
| Good | < 5% |
| Fair | < 10% |
| Poor | < 20% |
| Critical | >= 20% |

Only units with some duplication are reported.

## Example output

```
$ mdlr check packages/eslint-plugin/src/rules
metric           symbol                                                                  value  bucket
duplication_pct  packages/eslint-plugin/src/rules/no-floating-promises.ts::isFunctionParam  100%   critical
duplication_pct  packages/eslint-plugin/src/rules/no-misused-promises.ts::isFunctionParam   100%   critical
duplication_pct  packages/eslint-plugin/src/rules/no-use-before-define.ts::isOuterEnum      100%   critical
```

## Configuration

```yaml
cpd:
  min_tokens: 50   # fewest tokens a copy, and a unit's part of it, must have
thresholds:
  duplication_pct:
    excellent: 3
    good: 5
    fair: 10
    poor: 20
```

Raise `min_tokens` to see only larger copies. Copy detection is skipped entirely when `duplication_pct` is in `disabled_metrics`.
