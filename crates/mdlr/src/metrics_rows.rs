//! Metric row collection for CLI output.

use crate::config::{Bucket, Config, MetricThresholds, TwoSidedThresholds};
use crate::ignores_store::Ignores;
use mdlr_metrics::{
    ComplexityMetrics, CoverageMetrics, DistributionMetrics, SortDirection,
};
use std::collections::HashMap;

/// A metric row: (metric_name, symbol, value, bucket)
pub type MetricRow = (String, String, String, String);

struct ScoredRow {
    metric_name: String,
    symbol: String,
    value: String,
    bucket: Bucket,
}

impl ScoredRow {
    fn into_row(self) -> MetricRow {
        (self.metric_name, self.symbol, self.value, self.bucket.to_string())
    }

    /// Higher = worse; rows sort descending on this.
    fn severity(&self) -> u8 {
        match self.bucket {
            Bucket::Excellent => 0,
            Bucket::Good => 1,
            Bucket::Fair => 2,
            Bucket::Poor => 3,
            Bucket::Critical => 4,
        }
    }
}

pub struct MetricsBundle<'a> {
    pub complexity: &'a ComplexityMetrics,
    /// Incoming call-graph edges per unit id; feeds `function_size`'s low side.
    pub caller_counts: &'a HashMap<String, usize>,
    /// Absent when `duplication_pct` is disabled.
    pub duplication: Option<&'a DistributionMetrics>,
    /// Present iff the user passed `--cov`.
    pub coverage: Option<&'a CoverageMetrics>,
}

/// Walk a distribution, optionally restricted to one symbol, pushing
/// whatever rows `score` produces.
fn collect_rows(
    distribution: &[(String, usize)],
    filter: Option<&str>,
    rows: &mut Vec<ScoredRow>,
    score: impl Fn(&str, usize) -> Option<ScoredRow>,
) {
    for (name, value) in distribution {
        if filter.is_none_or(|f| name == f)
            && let Some(row) = score(name, *value)
        {
            rows.push(row);
        }
    }
}

/// Specification for collecting an integer metric.
///
/// `direction` controls both the threshold evaluation (which end of the
/// range is "worse") and which side of `boring_threshold` to keep:
/// - `Desc`: keep entries with `value > boring_threshold` (boring = small).
/// - `Asc`:  keep entries with `value < boring_threshold` (boring = large).
pub(crate) struct IntMetricSpec<'a> {
    pub(crate) name: &'static str,
    pub(crate) distribution: &'a [(String, usize)],
    thresholds: MetricThresholds,
    boring_threshold: usize,
    direction: SortDirection,
}

impl IntMetricSpec<'_> {
    fn is_interesting(&self, value: usize) -> bool {
        match self.direction {
            SortDirection::Desc => value > self.boring_threshold,
            SortDirection::Asc => value < self.boring_threshold,
        }
    }

    pub(crate) fn bucket_for(&self, value: usize) -> Bucket {
        match self.direction {
            SortDirection::Desc => self.thresholds.evaluate(value as f64),
            SortDirection::Asc => self.thresholds.evaluate_asc(value as f64),
        }
    }

    fn format_value(&self, value: usize) -> String {
        match self.name {
            "line_cov" | "duplication_pct" => format!("{value}%"),
            _ => value.to_string(),
        }
    }

    fn score(&self, symbol: &str, value: usize) -> Option<ScoredRow> {
        self.is_interesting(value).then(|| ScoredRow {
            metric_name: self.name.to_string(),
            symbol: symbol.to_string(),
            value: self.format_value(value),
            bucket: self.bucket_for(value),
        })
    }
}

/// Specification for collecting `function_size`, the only two-sided metric:
/// both extremes are bad. The high side always applies; the low side applies
/// only to units with exactly one visible caller — the single-caller
/// pass-through case where "inline into the caller" is well-defined. Units
/// with no visible caller (callers unknown to the graph: trait dispatch, pub
/// API, entry points) or with two or more (shared helpers) are exempt and
/// evaluated against the high side only.
pub(crate) struct TwoSidedSizeSpec<'a> {
    pub(crate) distribution: &'a [(String, usize)],
    thresholds: &'a TwoSidedThresholds,
    caller_counts: &'a HashMap<String, usize>,
}

impl<'a> TwoSidedSizeSpec<'a> {
    fn new(
        m: &MetricsBundle<'a>,
        thresholds: &'a TwoSidedThresholds,
    ) -> TwoSidedSizeSpec<'a> {
        TwoSidedSizeSpec {
            distribution: &m.complexity.size.distribution,
            thresholds,
            caller_counts: m.caller_counts,
        }
    }

    fn low_side_applies(&self, symbol: &str) -> bool {
        self.caller_counts.get(symbol).copied().unwrap_or(0) == 1
    }

    pub(crate) fn bucket_for(&self, symbol: &str, value: usize) -> Bucket {
        if self.low_side_applies(symbol) {
            self.thresholds.evaluate(value as f64)
        } else {
            self.thresholds.high.evaluate(value as f64)
        }
    }

    fn score(&self, symbol: &str, value: usize) -> Option<ScoredRow> {
        // A 1-liner exempt from the low side has nothing left to flag.
        if value <= 1 && !self.low_side_applies(symbol) {
            return None;
        }
        Some(ScoredRow {
            metric_name: "function_size".to_string(),
            symbol: symbol.to_string(),
            value: value.to_string(),
            bucket: self.bucket_for(symbol, value),
        })
    }
}

/// The line_cov / uncov_branches specs, present only when `--cov` was
/// passed. Skip 100% covered: boring 100 with Asc keeps everything below
/// 100% in, so a unit at exactly 100% drops out.
fn coverage_specs<'a>(
    cov: &'a CoverageMetrics,
    th: &HashMap<String, MetricThresholds>,
) -> Vec<IntMetricSpec<'a>> {
    let mut specs = vec![IntMetricSpec {
        name: "line_cov",
        distribution: &cov.line_cov.distribution,
        thresholds: th["line_cov"].clone(),
        boring_threshold: 100,
        direction: SortDirection::Asc,
    }];
    if cov.has_branches {
        specs.push(IntMetricSpec {
            name: "uncov_branches",
            distribution: &cov.uncov_branches.distribution,
            thresholds: th["uncov_branches"].clone(),
            boring_threshold: 0,
            direction: SortDirection::Desc,
        });
    }
    specs
}

/// Bundled metric specifications for collection. The single registry of
/// which distributions and thresholds each metric reads, shared by the text
/// rows and the symbol JSON view.
pub(crate) struct MetricSpecs<'a> {
    pub(crate) int_specs: Vec<IntMetricSpec<'a>>,
    pub(crate) function_size_spec: Option<TwoSidedSizeSpec<'a>>,
}

impl<'a> MetricSpecs<'a> {
    pub(crate) fn new(m: &MetricsBundle<'a>, config: &'a Config) -> Self {
        let th = config.thresholds.by_name();
        let mut int_specs = vec![IntMetricSpec {
            name: "cognitive",
            distribution: &m.complexity.cognitive.distribution,
            thresholds: th["cognitive"].clone(),
            boring_threshold: 1,
            direction: SortDirection::Desc,
        }];
        if let Some(dup) = m.duplication {
            int_specs.push(IntMetricSpec {
                name: "duplication_pct",
                distribution: &dup.distribution,
                thresholds: th["duplication_pct"].clone(),
                boring_threshold: 0,
                direction: SortDirection::Desc,
            });
        }
        if let Some(cov) = m.coverage {
            int_specs.extend(coverage_specs(cov, &th));
        }
        // Disabling is output-control: drop specs so no view shows them.
        int_specs.retain(|spec| !config.is_disabled(spec.name));

        let function_size_spec =
            (!config.is_disabled("function_size")).then(|| {
                TwoSidedSizeSpec::new(m, &config.thresholds.function_size)
            });

        MetricSpecs { int_specs, function_size_spec }
    }

    /// Collect rows from every spec. `filter` restricts to one symbol
    /// (symbol view); `None` collects everything (global sorting mode).
    /// Collection order is the top-k tie-break.
    fn collect(&self, filter: Option<&str>) -> Vec<ScoredRow> {
        let mut rows = Vec::new();
        for spec in &self.int_specs {
            collect_rows(spec.distribution, filter, &mut rows, |s, v| {
                spec.score(s, v)
            });
        }
        if let Some(spec) = &self.function_size_spec {
            collect_rows(spec.distribution, filter, &mut rows, |s, v| {
                spec.score(s, v)
            });
        }
        rows
    }
}

const METRIC_ORDER: &[&str] = &[
    "function_size",
    "cognitive",
    "duplication_pct",
    "line_cov",
    "uncov_branches",
];

/// Sort scored rows by severity, break ties on coverage, apply the limit, then
/// group by metric in canonical order.
///
/// `line_cov` maps unit id to coverage percentage and is empty unless `--cov`
/// was passed. Ties are broken *within one metric*: among units the same metric
/// scores in the same bucket, the least-covered comes first, because an
/// untested complex function is a worse use of the agent's next turn than an
/// equally complex one the tests already exercise.
///
/// Deliberately not a global tie-break. Severity buckets are coarse — hundreds
/// of rows share `critical` — so ranking the whole bucket by coverage lets a
/// trivial untested unit outrank a genuinely alarming one under a different
/// metric. Confining it to each metric's own run keeps cross-metric order at
/// what the collector produced, and without `--cov` nothing moves at all.
fn sort_and_group(
    mut scored_rows: Vec<ScoredRow>,
    k: i32,
    line_cov: &HashMap<&str, usize>,
) -> Vec<MetricRow> {
    // `collect` appends one spec's rows at a time, so a metric's rows are
    // already contiguous here.
    for run in scored_rows.chunk_by_mut(|a, b| a.metric_name == b.metric_name)
    {
        run.sort_by_key(|row| {
            line_cov.get(row.symbol.as_str()).copied().unwrap_or(100)
        });
    }
    // Stable, so the coverage order within each metric survives.
    scored_rows.sort_by(|a, b| b.severity().cmp(&a.severity()));

    let selected: Vec<ScoredRow> = if k < 0 {
        scored_rows
    } else {
        scored_rows.into_iter().take(k as usize).collect()
    };

    let mut grouped: HashMap<String, Vec<ScoredRow>> = HashMap::new();
    for row in selected {
        grouped.entry(row.metric_name.clone()).or_default().push(row);
    }

    let mut rows = Vec::new();
    for metric_name in METRIC_ORDER {
        if let Some(metric_rows) = grouped.remove(*metric_name) {
            for row in metric_rows {
                rows.push(row.into_row());
            }
        }
    }
    rows
}

/// Which rows `collect_metric_rows` returns.
pub enum RowSelection<'a> {
    /// One symbol's rows, unsorted and unlimited.
    Symbol(&'a str),
    /// Top-k rows across all metrics, prioritized by severity (critical
    /// first, then poor, fair, good, excellent) and grouped by metric for
    /// display. Negative k collects all rows.
    Top(i32),
}

/// Collect metric rows for text output.
pub fn collect_metric_rows(
    metrics: &MetricsBundle,
    config: &Config,
    selection: RowSelection,
    ignores: &Ignores,
) -> Vec<MetricRow> {
    let specs = MetricSpecs::new(metrics, config);
    let filter = match selection {
        RowSelection::Symbol(s) => Some(s),
        RowSelection::Top(_) => None,
    };

    let mut rows = specs.collect(filter);
    rows.retain(|row| !ignores.is_ignored(&row.symbol, &row.metric_name));

    match selection {
        RowSelection::Symbol(_) => {
            rows.into_iter().map(ScoredRow::into_row).collect()
        }
        RowSelection::Top(k) => {
            let line_cov = metrics
                .coverage
                .map(|c| {
                    c.line_cov
                        .distribution
                        .iter()
                        .map(|(id, pct)| (id.as_str(), *pct))
                        .collect()
                })
                .unwrap_or_default();
            sort_and_group(rows, k, &line_cov)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_side_flags_only_single_caller_units() {
        let thresholds = Config::default().thresholds.function_size;
        let distribution = vec![
            ("pass_through".to_string(), 1),
            ("trait_impl".to_string(), 1),
            ("shared_getter".to_string(), 1),
            ("small_single_caller".to_string(), 3),
            ("big".to_string(), 250),
        ];
        let caller_counts = HashMap::from([
            ("pass_through".to_string(), 1),
            // trait_impl absent from the map -> no known caller, exempt
            ("shared_getter".to_string(), 30),
            ("small_single_caller".to_string(), 1),
            ("big".to_string(), 1),
        ]);
        let spec = TwoSidedSizeSpec {
            distribution: &distribution,
            thresholds: &thresholds,
            caller_counts: &caller_counts,
        };

        let mut rows = Vec::new();
        collect_rows(spec.distribution, None, &mut rows, |s, v| {
            spec.score(s, v)
        });
        let by_symbol: HashMap<&str, Bucket> =
            rows.iter().map(|r| (r.symbol.as_str(), r.bucket)).collect();

        // One caller: low side applies.
        assert_eq!(by_symbol["pass_through"], Bucket::Poor);
        assert_eq!(by_symbol["small_single_caller"], Bucket::Fair);
        // Exempt 1-liners are boring and produce no row at all.
        assert!(!by_symbol.contains_key("trait_impl"));
        assert!(!by_symbol.contains_key("shared_getter"));
        // The high side is unaffected by the caller count.
        assert_eq!(by_symbol["big"], Bucket::Critical);
    }

    fn row(metric: &str, symbol: &str, bucket: Bucket) -> ScoredRow {
        ScoredRow {
            metric_name: metric.to_string(),
            symbol: symbol.to_string(),
            value: "1".to_string(),
            bucket,
        }
    }

    #[test]
    fn coverage_breaks_ties_within_a_metric() {
        let rows = vec![
            row("cognitive", "covered", Bucket::Critical),
            row("cognitive", "untested", Bucket::Critical),
            row("cognitive", "merely_poor", Bucket::Poor),
        ];
        let cov = HashMap::from([("covered", 90), ("untested", 10)]);

        let out = sort_and_group(rows, -1, &cov);
        let symbols: Vec<&str> = out.iter().map(|r| r.1.as_str()).collect();
        // Severity still leads; the untested unit wins the tie inside it.
        assert_eq!(symbols, ["untested", "covered", "merely_poor"]);
    }

    #[test]
    fn coverage_never_reorders_across_metrics() {
        // A critical function_size row on untested code must not displace a
        // critical cognitive row that happens to be partly covered.
        let rows = vec![
            row("cognitive", "covered_hotspot", Bucket::Critical),
            row("function_size", "untested_helper", Bucket::Critical),
        ];
        let cov =
            HashMap::from([("covered_hotspot", 80), ("untested_helper", 0)]);

        // k = 1 so the assertion observes top-k selection rather than the
        // canonical display grouping.
        let out = sort_and_group(rows, 1, &cov);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, "cognitive");
    }

    #[test]
    fn without_coverage_the_order_is_untouched() {
        let rows = vec![
            row("cognitive", "a", Bucket::Critical),
            row("cognitive", "b", Bucket::Critical),
        ];
        let out = sort_and_group(rows, -1, &HashMap::new());
        let symbols: Vec<&str> = out.iter().map(|r| r.1.as_str()).collect();
        assert_eq!(symbols, ["a", "b"]);
    }
}
