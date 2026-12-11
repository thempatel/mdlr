//! Handlers for the `mdlr metrics` command.

use anyhow::{Result, bail};

use crate::cli::MetricsCommand;
use crate::config;
use crate::find_project_root;
use std::path::Path;

/// Canonical metric names with their agent-facing descriptions.
const METRIC_DESCRIPTIONS: &[(&str, &str)] = &[
    (
        "function_size",
        "Function size in lines of code. Two-sided: both extremes are bad. High values suggest functions that are hard to understand and test — consider splitting. Low values (a 1-2 line function) are flagged only when the function has exactly one caller in the call graph: a single-caller pass-through that adds indirection without abstraction — consider inlining it into its caller. Tiny functions with no known caller (trait dispatch, pub API, entry points) or with several callers (shared helpers, accessors) are never flagged; do not inline those.",
    ),
    (
        "cognitive",
        "Cognitive complexity of a function. Penalizes nesting depth — a branch inside a loop inside a branch costs more than three flat branches. High values indicate code that is hard to understand.",
    ),
    (
        "duplication_pct",
        "Percentage of a unit's lines that are part of a block copied elsewhere in the project (copy-paste detection on normalized tokens: renamed identifiers and changed literals still match). A unit counts only the part of a copy inside it, and only when that part is at least `cpd.min_tokens` tokens (default 50), so short look-alike functions such as constructors that only call `super()` are not flagged. Duplicated lines go to the innermost unit containing them. High values indicate copy-pasted code that should become a shared function.",
    ),
    (
        "line_cov",
        "Per-function line coverage percentage (0-100), computed from an LCOV file passed via `--cov`. Each function's value is the share of its own DA-instrumented lines that ran at least once; lines inside nested units (closures, methods) attribute to the nested unit, not the parent. LOWER values are worse — a function reporting 0 may have no records in the lcov (stale or incomplete coverage run) or may genuinely have no tests.",
    ),
    (
        "uncov_branches",
        "Per-function count of LCOV BRDA records inside the function's span where `taken == 0` — branches that never fired in the test run. Only emitted when the input lcov contains BRDA records; omitted (with a hazard warning) otherwise. Higher values mean more untested code paths.",
    ),
];

pub fn handle_metrics(
    command: MetricsCommand,
    explicit_root: Option<&Path>,
) -> Result<()> {
    // Load config (if any) so we can flag disabled metrics. Falls back to
    // defaults when run outside a project.
    let root = find_project_root(Path::new("."), explicit_root);
    let config = config::load_from_dir(&root).unwrap_or_default();

    match command {
        MetricsCommand::Ls => {
            print_metric_list(&config);
            Ok(())
        }
        MetricsCommand::Get { name } => print_metric_detail(&name, &config),
    }
}

/// Print every metric with its description, flagging disabled ones.
fn print_metric_list(config: &config::Config) {
    for (name, description) in METRIC_DESCRIPTIONS {
        let suffix =
            if config.is_disabled(name) { "  (disabled)" } else { "" };
        println!("{}{}", name, suffix);
        println!("  {}", description);
        println!();
    }
}

/// Print a higher-is-worse threshold table (fields are upper bounds).
fn print_desc_thresholds(indent: &str, t: &config::MetricThresholds) {
    println!("{indent}excellent  < {}", t.excellent);
    println!("{indent}good       < {}", t.good);
    println!("{indent}fair       < {}", t.fair);
    println!("{indent}poor       < {}", t.poor);
    println!("{indent}critical   >= {}", t.poor);
}

/// Print one metric's description, disabled state, and thresholds.
fn print_metric_detail(name: &str, config: &config::Config) -> Result<()> {
    let Some((name, description)) =
        METRIC_DESCRIPTIONS.iter().find(|(n, _)| *n == name)
    else {
        bail!(
            "Unknown metric '{}'. Run 'mdlr metrics ls' to see available metrics.",
            name
        );
    };

    println!("{}", name);
    println!("  {}", description);
    if config.is_disabled(name) {
        println!("  (disabled — suppressed from check output)");
    }
    println!();

    if *name == "function_size" {
        let t = &config.thresholds.function_size;
        println!("thresholds (two-sided):");
        println!("  high side (always applies):");
        print_desc_thresholds("    ", &t.high);
        println!("  low side (only with exactly one caller):");
        println!("    excellent  >= {}", t.low.excellent);
        println!("    good       >= {}", t.low.good);
        println!("    fair       >= {}", t.low.fair);
        println!("    poor       >= {}", t.low.poor);
        println!("    critical   < {}", t.low.poor);
    } else if let Some(t) = config.thresholds.get(name) {
        println!("thresholds:");
        print_desc_thresholds("  ", &t);
    } else {
        println!("(no thresholds defined)");
    }
    Ok(())
}
