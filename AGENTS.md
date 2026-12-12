# Claude Code Instructions

## Documentation

Documentation lives in `docs/` with the following structure:

```
docs/
├── README.md                 # Installation, quick start, index linking to all docs
├── metrics/                  # One page per metric, plus overview.md
├── reference/                # CLI, configuration, languages, releasing
└── plans/, research.md       # Design notes from past work; not kept current
```

### When to Update Docs

Update documentation when:

- **Adding a new metric**: Create `docs/metrics/<metric-name>.md` and add to `docs/metrics/overview.md` and `docs/README.md`
- **Changing how a metric is computed or its defaults**: Update `docs/metrics/<metric-name>.md` and `docs/reference/config.md`
- **Adding a CLI command or flag**: Update `docs/reference/cli.md`
- **Adding or changing language support**: Update `docs/reference/languages.md`
- **Changing configuration**: Update `docs/reference/config.md`
- **Changing installation or release steps**: Update `docs/README.md` and `docs/reference/releasing.md`

### Documentation Style

- Use tables for structured information
- Include code examples with realistic output
- Keep explanations concise
- Link between related docs using relative paths
- Update `docs/README.md` index when adding new files

## Adding Features

### New Metric

1. Add the computation to `crates/mdlr-metrics/src/` and export it from its `lib.rs`
2. Wire it into `compute_all_metrics` in `crates/mdlr/src/check.rs`, the row specs and `METRIC_ORDER` in `crates/mdlr/src/metrics_rows.rs`, and the diff-mode filter in `crates/mdlr/src/display_scope.rs`
3. Add its thresholds to `crates/mdlr/src/config/types.rs`
4. **Add it to the metrics list in `crates/mdlr/src/metrics_commands.rs`** with a description explaining what high/low values indicate
5. Add it to `METRIC_NAMES` in `crates/mdlr/src/config/types.rs` and, if it has JSON output, to `crates/mdlr/src/json_output.rs`
6. Add a line to "Key Metrics" in `crates/mdlr/src/prompt.md`
7. Create `docs/metrics/<metric-name>.md`
8. Update `docs/metrics/overview.md`, `docs/README.md` and `docs/reference/config.md`

**Important**: If a metric's meaning or interpretation changes, update its description in `crates/mdlr/src/metrics_commands.rs` accordingly.

### New Language

1. Add a tree-sitter grammar dependency and a module under `crates/mdlr-extract/src/lang/` implementing `Language` (units, ids, calls, cognitive complexity)
2. Register its extensions in `crates/mdlr-extract/src/lang/mod.rs`
3. Add tests in `crates/mdlr-extract/tests/<language>.rs`
4. Update `docs/reference/languages.md`

### New CLI Command

1. Add to the enums in `crates/mdlr/src/cli.rs`
2. Add a handler in `crates/mdlr/src/main.rs`
3. Update `docs/reference/cli.md`
4. Update `crates/mdlr/src/prompt.md` if the command affects the typical workflow

### Updating Functionality

When changing CLI behavior, flags, metrics, or workflow:

- Update `crates/mdlr/src/prompt.md` to reflect the changes (this is the agent-facing prompt output by `mdlr prompt`)

## Running mdlr

* **IMPORTANT**: Prefer to run `mdlr` as a direct binary, not via `cargo run`.
* **IMPORTANT**: Use `task link` to build `mdlr` and the related tools.
