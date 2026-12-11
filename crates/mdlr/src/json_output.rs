//! JSON output formatting for the CLI.

use std::collections::HashMap;

use mdlr_core::Unit;
use mdlr_metrics::{ComplexityMetrics, CoverageMetrics, DistributionMetrics};

use crate::config::{Bucket, Config};

/// Map of unit id -> unit, used to attach source `file`/`lines` to each
/// distribution entry.
pub type UnitMap<'a> = HashMap<&'a str, &'a Unit>;

/// Build a unit id -> unit lookup from a slice of units.
pub fn unit_map(units: &[Unit]) -> UnitMap<'_> {
    units.iter().map(|u| (u.id.as_str(), u)).collect()
}

/// Build one distribution array. Each entry carries the entry key (`id_key`),
/// its `value_key`, a severity `bucket` (from `bucket_of`), and — when the
/// entry's id resolves to a unit — the source `file` and `lines` span.
fn distribution_json(
    distribution: &[(String, usize)],
    id_key: &str,
    value_key: &str,
    units: &UnitMap,
    bucket_of: impl Fn(&str, usize) -> Bucket,
) -> Vec<serde_json::Value> {
    distribution
        .iter()
        .map(|(id, val)| {
            let mut entry = serde_json::json!({
                id_key: id,
                value_key: val,
                "bucket": bucket_of(id, *val),
            });
            if let Some(unit) = units.get(id.as_str()) {
                entry["file"] = serde_json::json!(unit.file.to_string_lossy());
                entry["lines"] = serde_json::json!({
                    "start": unit.span.start_line,
                    "end": unit.span.end_line,
                });
            }
            entry
        })
        .collect()
}

/// Build JSON for complexity metrics with distributions
pub fn build_complexity_json(
    complexity: &ComplexityMetrics,
    config: &Config,
    units: &UnitMap,
    caller_counts: &HashMap<String, usize>,
) -> serde_json::Value {
    let th = config.thresholds.by_name();
    // function_size is two-sided: the low side applies only to units with
    // exactly one caller; everything else is evaluated against the high side.
    let size = &config.thresholds.function_size;
    let size_bucket = |id: &str, v: usize| {
        if caller_counts.get(id).copied().unwrap_or(0) == 1 {
            size.evaluate(v as f64)
        } else {
            size.high.evaluate(v as f64)
        }
    };
    serde_json::json!({
        "size": {
            "max": complexity.size.max,
            "mean": complexity.size.mean,
            "p90": complexity.size.p90,
            "distribution": distribution_json(&complexity.size.distribution, "id", "lines", units, size_bucket),
        },
        "cognitive": {
            "max": complexity.cognitive.max,
            "mean": complexity.cognitive.mean,
            "p90": complexity.cognitive.p90,
            "distribution": distribution_json(&complexity.cognitive.distribution, "id", "complexity", units, |_, v| th["cognitive"].evaluate(v as f64)),
        },
    })
}

/// Build JSON for `duplication_pct`; units without duplicated lines are left
/// out of the distribution.
pub fn build_duplication_json(
    dup: &DistributionMetrics,
    config: &Config,
    units: &UnitMap,
) -> serde_json::Value {
    let thresholds = &config.thresholds.duplication_pct;
    serde_json::json!({
        "max": dup.max,
        "mean": dup.mean,
        "p90": dup.p90,
        "distribution": distribution_json(&dup.distribution, "id", "duplication_pct", units, |_, v| thresholds.evaluate(v as f64)),
    })
}

/// Build JSON for coverage metrics. `uncov_branches` is omitted when the
/// input lcov had no BRDA records.
pub fn build_coverage_json(cov: &CoverageMetrics) -> serde_json::Value {
    let line_dist: Vec<_> = cov
        .line_cov
        .distribution
        .iter()
        .map(|(id, pct)| serde_json::json!({"id": id, "line_cov_pct": pct}))
        .collect();
    let mut out = serde_json::json!({
        "line_cov": {
            "max": cov.line_cov.max,
            "mean": cov.line_cov.mean,
            "p90": cov.line_cov.p90,
            "distribution": line_dist,
        },
        "has_branches": cov.has_branches,
        "units_analyzed": cov.units_analyzed,
        "units_without_data": cov.units_without_data,
    });
    if cov.has_branches {
        let br_dist: Vec<_> = cov
            .uncov_branches
            .distribution
            .iter()
            .map(|(id, n)| serde_json::json!({"id": id, "uncov_branches": n}))
            .collect();
        out["uncov_branches"] = serde_json::json!({
            "max": cov.uncov_branches.max,
            "mean": cov.uncov_branches.mean,
            "p90": cov.uncov_branches.p90,
            "distribution": br_dist,
        });
    }
    out
}
