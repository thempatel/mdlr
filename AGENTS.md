# Claude Code Instructions

## Documentation

Documentation lives in `docs/` with the following structure:

```
docs/
├── README.md                 # Index linking to all docs
├── getting-started/          # Installation and quick start
├── metrics/                  # Metric explanations and interpretation
└── reference/                # CLI, graph structure, languages, sessions
```

### When to Update Docs

Update documentation when:

- **Adding a new metric**: Create `docs/metrics/<metric-name>.md` and add to `docs/metrics/overview.md` and `docs/README.md`
- **Adding a CLI command**: Update `docs/reference/cli.md`
- **Adding language support**: Update `docs/reference/languages.md`
- **Changing graph structure**: Update `docs/reference/graph.md`
- **Changing session storage**: Update `docs/reference/sessions.md`
- **Changing installation steps**: Update `docs/README.md`

### Documentation Style

- Use tables for structured information
- Include code examples with realistic output
- Keep explanations concise
- Link between related docs using relative paths
- Update `docs/README.md` index when adding new files

## Adding Features

### New Metric

1. Add the computation to `crates/mdlr-metrics/src/` and export it from its `lib.rs`
2. Wire it into `compute_all_metrics` in `crates/mdlr/src/check.rs` and the row specs in `crates/mdlr/src/metrics_rows.rs`
3. Add its thresholds to `crates/mdlr/src/config/types.rs`
4. **Add it to the metrics list in `crates/mdlr/src/metrics_commands.rs`** with a description explaining what high/low values indicate
5. Create `docs/metrics/<metric-name>.md`
6. Update `docs/metrics/overview.md` and `docs/README.md`

**Important**: If a metric's meaning or interpretation changes, update its description in `crates/mdlr/src/metrics_commands.rs` accordingly.

### New Language

1. Add a tree-sitter grammar dependency and a module under `crates/mdlr-extract/src/lang/` implementing `Language` (units, ids, calls, cognitive complexity)
2. Register its extensions in `crates/mdlr-extract/src/lang/mod.rs`
3. Add tests in `crates/mdlr-extract/tests/<language>.rs`
4. Update `docs/reference/languages.md`

### New CLI Command

1. Add to `src/cli.rs` enums
2. Add handler in `src/main.rs`
3. Update `docs/reference/cli.md`
4. Update `src/prompt.md` if the command affects the typical workflow

### Updating Functionality

When changing CLI behavior, flags, or workflow:

- Update `src/prompt.md` to reflect the changes (this is the agent-facing prompt output by `mdlr prompt`)

## Running mdlr

* **IMPORTANT**: Prefer to run `mdlr` as a direct binary, not via `cargo run`.
* **IMPORTANT**: Use `task link` to build `mdlr` and the related tools.
