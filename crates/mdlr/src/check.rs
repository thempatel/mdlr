use anyhow::{Result, bail};
use std::env;
use std::path::{Path, PathBuf};

use crate::cli::OutputFormat;
use crate::config;
use crate::display_scope::{self, DisplayScope};
use crate::find_project_root;
use crate::progress::CheckProgress;
use crate::project::Project;
use crate::timing;
use mdlr_core::{Graph, Token, Unit, build_with_progress as build_graph};
use mdlr_extract::FileUnits;
use mdlr_metrics::{
    ComplexityMetrics, CoverageMetrics, DistributionMetrics, FileTokens,
    LcovData, caller_counts, compute_duplication,
};
use std::collections::HashMap;

pub(crate) use crate::check_scope::{CheckFilter, ScopeInfo};
use crate::check_scope::{
    resolve_check_filter, resolve_filter_dir, select_units,
};

/// Bundle of all computed metrics for a graph
pub(crate) struct ComputedMetrics {
    pub(crate) graph: Graph,
    pub(crate) complexity: ComplexityMetrics,
    /// Incoming edges per unit id over the whole loaded graph. Not a reported
    /// metric: `function_size`'s low side reads it.
    pub(crate) caller_counts: HashMap<String, usize>,
    /// `None` when `duplication_pct` is disabled.
    pub(crate) duplication: Option<DistributionMetrics>,
    pub(crate) coverage: Option<CoverageMetrics>,
}

/// Context for the check command, bundling common resources
pub(crate) struct CheckContext {
    pub(crate) cwd: std::path::PathBuf,
    pub(crate) project: Project,
    config: config::Config,
    pub(crate) progress: CheckProgress,
}

impl CheckContext {
    pub(crate) fn new(
        explicit_root: Option<&Path>,
        quiet: bool,
    ) -> Result<Self> {
        let cwd = env::current_dir()?;
        let root = find_project_root(&cwd, explicit_root);
        let project = Project::open(&root);
        let config = config::load_from_dir(project.root())?;
        let progress = CheckProgress::new(quiet);
        Ok(CheckContext { cwd, project, config, progress })
    }

    /// Parse every source file in the project.
    pub(crate) fn extract(&self) -> Vec<FileUnits> {
        let spinner = self.progress.start_spinner("Parsing");
        let files = self.project.extract();
        spinner.finish();
        files
    }
}

/// Resolve the `--filter` folder and the run's `CheckFilter` from CLI args.
fn resolve_scope(
    args: &CheckArgs,
    ctx: &CheckContext,
) -> Result<(Option<PathBuf>, CheckFilter)> {
    let folder = resolve_filter_dir(args.filter.as_deref(), &ctx.cwd)?;
    let filter = resolve_check_filter(
        args.target.as_deref(),
        args.all,
        &ctx.cwd,
        ctx.project.root(),
    )?;
    Ok((folder, filter))
}

/// Emit hazard warnings about suspicious coverage results: no source files
/// matched, mostly-missing data, or no branch records.
fn warn_coverage_anomalies(progress: &CheckProgress, cov: &CoverageMetrics) {
    if cov.units_analyzed > 0
        && cov.lcov_files_total > 0
        && cov.lcov_files_matched == 0
    {
        progress.warn(&format!(
            "lcov references {} file(s) but none match any analyzed source — check that SF: paths point at source files mdlr sees (often a sourcemap issue: lcov references built .js while graph holds .ts, or paths are rooted differently than --root)",
            cov.lcov_files_total
        ));
    } else if cov.units_analyzed > 0
        && cov.units_without_data * 2 >= cov.units_analyzed
    {
        progress.warn(&format!(
            "{}/{} analyzed units had no coverage data — is the lcov file stale or incomplete?",
            cov.units_without_data, cov.units_analyzed
        ));
    }
    if !cov.has_branches {
        progress.warn(
            "lcov has no BRDA records — uncov_branches omitted (re-run coverage with branch instrumentation: c8 --all, coverage run --branch, llvm-cov --branch)",
        );
    }
}

/// Load `--cov` lcov files and compute coverage. Returns `None` when no
/// coverage files were passed or both coverage metrics are disabled.
fn compute_coverage(
    graph: &Graph,
    cov_files: &[PathBuf],
    repo_root: &Path,
    config: &config::Config,
    progress: &CheckProgress,
) -> Option<CoverageMetrics> {
    let coverage_disabled =
        config.is_disabled("line_cov") && config.is_disabled("uncov_branches");
    if cov_files.is_empty() || coverage_disabled {
        return None;
    }

    let spinner = progress.start_spinner("Loading coverage");
    let mut lcov = LcovData::new();
    let mut load_warnings: Vec<String> = Vec::new();
    for path in cov_files {
        let resolved = if path.is_absolute() {
            path.clone()
        } else {
            repo_root.join(path)
        };
        if let Err(e) = lcov.parse_and_merge(&resolved, repo_root) {
            load_warnings
                .push(format!("skipped --cov {}: {e}", resolved.display()));
        }
    }
    if load_warnings.is_empty() {
        spinner.finish();
    } else {
        spinner.finish_warn("partial");
    }
    for w in &load_warnings {
        progress.warn(w);
    }

    let cov = CoverageMetrics::compute(graph, &lcov, repo_root, None);
    warn_coverage_anomalies(progress, &cov);
    Some(cov)
}

/// `duplication_pct` for `graph`'s units, with copies looked for across
/// every file in `tokens`. `None` when the metric is disabled.
fn compute_duplication_pct(
    graph: &Graph,
    tokens: &[(PathBuf, Vec<Token>)],
    config: &config::Config,
    progress: &CheckProgress,
) -> Option<DistributionMetrics> {
    if config.is_disabled("duplication_pct") {
        return None;
    }
    let spinner = progress.start_spinner("Detecting duplicates");
    let files: Vec<FileTokens> = tokens
        .iter()
        .map(|(path, tokens)| FileTokens { path, tokens })
        .collect();
    let duplication = tracing::info_span!("cpd").in_scope(|| {
        compute_duplication(&files, &graph.units, config.cpd.min_tokens)
    });
    spinner.finish();
    Some(duplication)
}

#[tracing::instrument(name = "compute_metrics", skip_all)]
fn compute_all_metrics(
    units: Vec<Unit>,
    tokens: &[(PathBuf, Vec<Token>)],
    config: &config::Config,
    progress: &CheckProgress,
    cov_files: &[PathBuf],
    repo_root: &Path,
) -> ComputedMetrics {
    let unit_count = units.len() as u64;
    let bar = progress.start_bar("Building graph", unit_count);
    let graph = tracing::info_span!("build_graph")
        .in_scope(|| build_graph(units, |i| bar.set_position(i as u64)));
    bar.finish();

    let total = graph.units.len() as u64;
    let bar = progress.start_bar("Computing metrics", total);
    let complexity = ComplexityMetrics::compute_with_progress(&graph, |i| {
        bar.set_position(i as u64)
    });
    let caller_counts = caller_counts(&graph);
    bar.finish();

    let duplication =
        compute_duplication_pct(&graph, tokens, config, progress);
    let coverage =
        compute_coverage(&graph, cov_files, repo_root, config, progress);

    ComputedMetrics { graph, complexity, caller_counts, duplication, coverage }
}

/// Set up timing instrumentation if requested, returns a printer to call after work is done.
fn setup_timing(enabled: bool) -> Option<timing::TimingPrinter> {
    if !enabled {
        return None;
    }
    let (layer, printer) = timing::TimingLayer::new();
    let subscriber = tracing_subscriber::registry::Registry::default();
    use tracing_subscriber::layer::SubscriberExt;
    let subscriber = subscriber.with(layer);
    tracing::subscriber::set_global_default(subscriber)
        .expect("failed to set tracing subscriber");
    Some(printer)
}

/// Parse the project, select the units the filter keeps, and compute all
/// metrics.
///
/// In diff mode every unit is kept (metrics need the full graph) and the
/// returned [`DisplayScope`] holds the Changed Units — those whose span
/// overlaps a changed line.
fn extract_and_analyze(
    ctx: &CheckContext,
    filter: &CheckFilter,
    folder: Option<&Path>,
    progress: &CheckProgress,
    cov_files: &[PathBuf],
) -> Result<(ComputedMetrics, usize, Option<DisplayScope>)> {
    let mut files = ctx.extract();
    let file_count = files.len();
    // Copies are looked for across the whole project, whatever the filter.
    let tokens: Vec<(PathBuf, Vec<Token>)> = files
        .iter_mut()
        .map(|f| (f.path.clone(), std::mem::take(&mut f.tokens)))
        .collect();
    let (units, scope) =
        select_units(files, ctx.project.root(), filter, folder);

    if let CheckFilter::Symbol(symbol_id) = filter {
        if !units.iter().any(|u| u.id == *symbol_id) {
            bail!(
                "Symbol '{}' not found. Run 'mdlr ls' to see available symbols.",
                symbol_id
            );
        }
    }

    let mut computed = compute_all_metrics(
        units,
        &tokens,
        &ctx.config,
        progress,
        cov_files,
        ctx.project.root(),
    );
    if let Some(scope) = &scope {
        display_scope::apply(&mut computed, scope);
    }
    Ok((computed, file_count, scope))
}

/// Inputs for [`handle_check`], mirroring the CLI `check` subcommand plus the
/// global `--root` flag.
pub struct CheckArgs {
    pub target: Option<String>,
    pub k: i32,
    pub pretty: bool,
    pub format: OutputFormat,
    pub timing: bool,
    pub all: bool,
    pub filter: Option<String>,
    pub quiet: bool,
    pub cov: Vec<PathBuf>,
    pub root: Option<PathBuf>,
}

pub fn handle_check(args: CheckArgs) -> Result<()> {
    let printer = setup_timing(args.timing);
    let ctx = CheckContext::new(args.root.as_deref(), args.quiet)?;
    let (folder, filter) = resolve_scope(&args, &ctx)?;

    let (computed, file_count, scope) = extract_and_analyze(
        &ctx,
        &filter,
        folder.as_deref(),
        &ctx.progress,
        &args.cov,
    )?;

    let result = crate::check_output::render(
        &computed,
        &ctx.config,
        &crate::check_output::RenderArgs {
            format: args.format,
            k: args.k,
            pretty: args.pretty,
            file_count,
            filter: &filter,
            scope: scope.as_ref(),
        },
        &ctx.project,
    );

    if let Some(printer) = printer {
        printer.print();
    }

    result
}
