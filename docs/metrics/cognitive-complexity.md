# Cognitive Complexity

Cognitive complexity measures how difficult a function is to **understand**, using the SonarSource formulation. Unlike cyclomatic complexity which counts independent paths, cognitive complexity penalizes nesting depth — deeply nested code costs more than flat code with the same number of branches.

## How It Differs from Cyclomatic Complexity

| Code pattern | Cyclomatic | Cognitive |
|---|---|---|
| 3 sequential `if` statements | 4 | 3 |
| `if > if > if` (nested) | 4 | 6 |
| `while > for > if > if` | 5 | 14 |

The key insight: cyclomatic complexity treats all branches equally, but nested branches are harder to reason about because you must hold more context in your head.

## Scoring Rules

In every language:

- `if`, `match` / `switch` (the whole statement, not each arm), and loops add **1 + the current nesting depth**
- a plain `else` adds 1
- each `&&` / `||` (`and` / `or` in Python) adds 1
- the body of a branch, arm or loop is one level deeper than the statement; its condition is not

The cost of a construct = `1 (inherent) + nesting_depth (structural penalty)`.

The languages differ in a few places:

| | Rust | TypeScript / JS | Python | Go | Swift |
|---|---|---|---|---|---|
| Also scores 1 + nesting | — | ternary, `catch` | conditional expression, each `except` | type switch, `select` | ternary, `catch` |
| `else if` / `elif` | 1 + nesting | the inner `if` scores at the first `if`'s depth | 1 | 1 + nesting | the inner `if` scores at the first `if`'s depth |
| Closures / lambdas | body one level deeper | not counted toward the unit | body one level deeper | counted at the current depth | counted at the current depth |
| Not walked | macro arguments | — | — | `if`/`switch` initializers, `for` init and post clauses | — |

Swift's `guard` adds 1 at any depth, because it exits early instead of nesting. `guard let self else { ... }` adds nothing. Closures don't add depth, so an `if` inside `VStack { HStack { ... } }` scores the same as one at the top of `body`.

A function declared inside a function body (`function f() {}`, `def f():`, `fn f() {}`) adds nothing to the enclosing function's score. In TypeScript, Python and Swift it is a unit with its own score; in Rust it is not analyzed.

## Thresholds

| Bucket | Value |
|--------|-------|
| Excellent | < 5 |
| Good | < 10 |
| Fair | < 15 |
| Poor | < 25 |
| Critical | >= 25 |

## Example

```rust
fn process(items: &[Item]) -> Result<()> {     // nesting = 0
    for item in items {                         // +1 +0 = 1, nesting -> 1
        if item.is_valid() {                    // +1 +1 = 2, nesting -> 2
            match item.kind {                   // +1 +2 = 3, nesting -> 3
                Kind::A => {
                    if item.needs_update() {    // +1 +3 = 4, nesting -> 4
                        // ...
                    }
                }
                Kind::B => { /* ... */ }
            }
        } else {                                // +1 (else)
            // ...
        }
    }
    Ok(())
}
// Cognitive complexity: 1 + 2 + 3 + 4 + 1 = 11
```

## When to Act

High cognitive complexity often indicates:

- Deeply nested control flow that should be flattened (early returns, guard clauses)
- Functions doing too many things (extract sub-functions)
- Complex conditional logic that could be simplified or extracted into named predicates
