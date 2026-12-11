//! Text and JSON formatting for the `mdlr check` command. Consumes the
//! `ComputedMetrics` produced in [`crate::check`] and renders it, honoring
//! disabled metrics and per-symbol filtering.

use anyhow::Result;
use std::io::Write;

use crate::check::{CheckFilter, ComputedMetrics, ScopeInfo};
use crate::check_scope::describe_scope;
use crate::cli::OutputFormat;
use crate::config;
use crate::display_scope::DisplayScope;
use crate::json_output::{build_complexity_json, unit_map};
use crate::metrics_rows::{
    MetricSpecs, MetricsBundle, RowSelection, collect_metric_rows,
};
use crate::project::Project;

fn metrics_bundle(computed: &ComputedMetrics) -> MetricsBundle<'_> {
    MetricsBundle {
        complexity: &computed.complexity,
        caller_counts: &computed.caller_counts,
        duplication: computed.duplication.as_ref(),
        coverage: computed.coverage.as_ref(),
    }
}

/// Everything `render` needs beyond the computed metrics and config.
pub(crate) struct RenderArgs<'a> {
    pub format: OutputFormat,
    pub k: i32,
    pub pretty: bool,
    pub file_count: usize,
    pub filter: &'a CheckFilter,
    pub scope: Option<&'a DisplayScope>,
}

/// Render `check` results in the requested output format.
pub(crate) fn render(
    computed: &ComputedMetrics,
    config: &config::Config,
    args: &RenderArgs,
    project: &Project,
) -> anyhow::Result<()> {
    let scope_info = describe_scope(args.filter, args.scope);
    match args.format {
        OutputFormat::Text => format_text_output(
            computed,
            config,
            &TextOptions {
                k: args.k,
                pretty: args.pretty,
                filter: args.filter,
                scope: &scope_info,
            },
            project,
        ),
        OutputFormat::Json => {
            format_json_output(computed, config, args, &scope_info)
        }
    }
}

fn row_selection<'a>(filter: &'a CheckFilter, k: i32) -> RowSelection<'a> {
    match filter {
        CheckFilter::Symbol(s) => RowSelection::Symbol(s.as_str()),
        _ => RowSelection::Top(k),
    }
}

/// Presentation options for `format_text_output`.
struct TextOptions<'a> {
    k: i32,
    pretty: bool,
    filter: &'a CheckFilter,
    scope: &'a ScopeInfo,
}

fn format_text_output(
    computed: &ComputedMetrics,
    config: &config::Config,
    opts: &TextOptions,
    project: &Project,
) -> Result<()> {
    // Diff mode switches scope silently on git state; always say which scope
    // this run reported on.
    println!("scope: {}", opts.scope.description);

    let bundle = metrics_bundle(computed);
    let ignores = project.ignores().load_ignores().unwrap_or_default();
    let rows = collect_metric_rows(
        &bundle,
        config,
        row_selection(opts.filter, opts.k),
        &ignores,
    );

    if opts.pretty {
        let mut tw = tabwriter::TabWriter::new(vec![]);
        writeln!(tw, "metric\tsymbol\tvalue\tbucket")?;
        for (metric, symbol, value, bucket) in &rows {
            writeln!(tw, "{}\t{}\t{}\t{}", metric, symbol, value, bucket)?;
        }
        tw.flush()?;
        print!("{}", String::from_utf8_lossy(&tw.into_inner()?));
    } else {
        println!("metric\tsymbol\tvalue\tbucket");
        for (metric, symbol, value, bucket) in &rows {
            println!("{}\t{}\t{}\t{}", metric, symbol, value, bucket);
        }
    }

    let partial_count =
        computed.graph.units.iter().filter(|u| u.partial).count();
    if partial_count > 0 {
        eprintln!(
            "warning: {} unit(s) have partial extraction (compilation errors prevented full analysis)",
            partial_count
        );
    }

    Ok(())
}

fn format_json_output(
    computed: &ComputedMetrics,
    config: &config::Config,
    args: &RenderArgs,
    scope: &ScopeInfo,
) -> Result<()> {
    if let CheckFilter::Symbol(symbol_id) = args.filter {
        let output = build_symbol_json(computed, config, symbol_id);
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(());
    }

    let partial_count =
        computed.graph.units.iter().filter(|u| u.partial).count();

    let output = serde_json::json!({
        "scope": {
            "mode": scope.mode,
            "description": scope.description,
        },
        "files": {
            "extracted": args.file_count,
        },
        "units": computed.graph.units.len(),
        "partial_units": partial_count,
        "edges": computed.graph.edges.len(),
        "metrics": build_metrics_json(computed, config),
    });
    println!("{}", serde_json::to_string_pretty(&output)?);

    Ok(())
}

/// Assemble the full `metrics` JSON object, then drop any disabled metrics.
fn build_metrics_json(
    computed: &ComputedMetrics,
    config: &config::Config,
) -> serde_json::Value {
    // Lookup for attaching source file/lines to each distribution entry.
    let units = unit_map(&computed.graph.units);
    let mut metrics = serde_json::json!({
        "complexity": build_complexity_json(
            &computed.complexity,
            config,
            &units,
            &computed.caller_counts,
        ),
    });
    if let Some(dup) = computed.duplication.as_ref() {
        metrics["duplication"] =
            crate::json_output::build_duplication_json(dup, config, &units);
    }
    if let Some(cov) = computed.coverage.as_ref() {
        metrics["coverage"] = crate::json_output::build_coverage_json(cov);
    }

    prune_disabled_metrics(metrics.as_object_mut().expect("object"), config);
    metrics
}

/// Remove disabled metrics from the fields of the composite `complexity` and
/// `coverage` objects, dropping a composite entirely once it is emptied.
fn prune_disabled_metrics(
    metrics: &mut serde_json::Map<String, serde_json::Value>,
    config: &config::Config,
) {
    // (metric name, composite parent key, sub-field key)
    const NESTED: &[(&str, &str, &str)] = &[
        ("function_size", "complexity", "size"),
        ("cognitive", "complexity", "cognitive"),
        ("line_cov", "coverage", "line_cov"),
        ("uncov_branches", "coverage", "uncov_branches"),
    ];

    for (metric, parent, sub) in NESTED {
        if config.is_disabled(metric) {
            if let Some(obj) =
                metrics.get_mut(*parent).and_then(|v| v.as_object_mut())
            {
                obj.remove(*sub);
            }
        }
    }
    for parent in ["complexity", "coverage"] {
        let empty = metrics
            .get(parent)
            .and_then(|v| v.as_object())
            .is_some_and(|o| o.is_empty());
        if empty {
            metrics.remove(parent);
        }
    }
}

fn find_value(dist: &[(String, usize)], symbol_id: &str) -> Option<usize> {
    dist.iter().find(|(n, _)| n == symbol_id).map(|(_, v)| *v)
}

/// Build JSON output for a specific symbol. Reuses the [`MetricSpecs`]
/// registry so the symbol view and the text rows read the same
/// distributions and thresholds. Unlike text rows, every metric with a
/// value for the symbol is shown (no boring-value filtering).
fn build_symbol_json(
    computed: &ComputedMetrics,
    config: &config::Config,
    symbol_id: &str,
) -> serde_json::Value {
    let bundle = metrics_bundle(computed);
    let specs = MetricSpecs::new(&bundle, config);
    let mut metrics = serde_json::Map::new();
    let mut insert = |name: &str, value: usize, bucket: config::Bucket| {
        metrics.insert(
            name.to_string(),
            serde_json::json!({ "value": value, "bucket": bucket.to_string() }),
        );
    };

    for spec in &specs.int_specs {
        if let Some(value) = find_value(spec.distribution, symbol_id) {
            insert(spec.name, value, spec.bucket_for(value));
        }
    }
    if let Some(spec) = &specs.function_size_spec
        && let Some(value) = find_value(spec.distribution, symbol_id)
    {
        insert("function_size", value, spec.bucket_for(symbol_id, value));
    }

    let is_partial =
        computed.graph.units.iter().any(|u| u.id == symbol_id && u.partial);

    let mut output = serde_json::json!({
        "symbol": symbol_id,
        "metrics": metrics
    });
    if let Some(unit) = computed.graph.units.iter().find(|u| u.id == symbol_id)
    {
        output["file"] = serde_json::json!(unit.file.to_string_lossy());
        output["lines"] = serde_json::json!({
            "start": unit.span.start_line,
            "end": unit.span.end_line,
        });
    }
    if is_partial {
        output["partial"] = serde_json::json!(true);
    }
    output
}
