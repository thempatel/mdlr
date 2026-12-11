use serde::{Deserialize, Serialize};

/// Canonical bucket and per-metric threshold types live in `mdlr-metrics`;
/// re-exported here so config consumers have one import path.
pub use mdlr_metrics::{Bucket, MetricThresholds};

/// Thresholds for a two-sided metric — one where both extremes are bad.
/// `low` is evaluated lower-is-worse, `high` higher-is-worse; a value gets
/// the worse of the two buckets. The ideal range sits between
/// `low.excellent` and `high.excellent`.
///
/// Deserializes from either the split `{low: {...}, high: {...}}` form or
/// the old flat `{excellent, good, fair, poor}` form, which is treated as
/// the high side with the default low side.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(from = "TwoSidedRepr")]
pub struct TwoSidedThresholds {
    pub low: MetricThresholds,
    pub high: MetricThresholds,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum TwoSidedRepr {
    Flat(MetricThresholds),
    Split(SplitRepr),
}

/// `deny_unknown_fields` keeps a malformed flat form (e.g. a lone
/// `excellent: 20`) from silently matching as an empty split form.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SplitRepr {
    low: Option<MetricThresholds>,
    high: Option<MetricThresholds>,
}

impl From<TwoSidedRepr> for TwoSidedThresholds {
    fn from(repr: TwoSidedRepr) -> Self {
        let d = DEFAULT_FUNCTION_SIZE;
        match repr {
            TwoSidedRepr::Flat(high) => Self { low: d.low, high },
            TwoSidedRepr::Split(s) => Self {
                low: s.low.unwrap_or(d.low),
                high: s.high.unwrap_or(d.high),
            },
        }
    }
}

impl TwoSidedThresholds {
    /// Evaluate against both sides, taking the worse bucket. Callers that
    /// exempt a unit from the low side use `self.high.evaluate()` directly.
    pub fn evaluate(&self, value: f64) -> Bucket {
        let low = self.low.evaluate_asc(value);
        let high = self.high.evaluate(value);
        if (low as u8) > (high as u8) { low } else { high }
    }
}

/// All thresholds configuration. Container-level `#[serde(default)]` fills any
/// missing field from the `Default` impl below, so a config may override just
/// the metrics it cares about.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ThresholdsConfig {
    pub function_size: TwoSidedThresholds,
    pub cognitive: MetricThresholds,
    pub duplication_pct: MetricThresholds,
    pub line_cov: MetricThresholds,
    pub uncov_branches: MetricThresholds,
}

/// Shorthand constructor for default threshold tables.
const fn mt(
    excellent: f64,
    good: f64,
    fair: f64,
    poor: f64,
) -> MetricThresholds {
    MetricThresholds { excellent, good, fair, poor }
}

/// Default `function_size` thresholds. Two-sided: tiny functions are flagged
/// too, but only when they have exactly one caller (single-caller
/// pass-throughs). The low
/// `poor: 1` keeps critical unreachable on the low side — a 1-liner never
/// outranks a god function.
const DEFAULT_FUNCTION_SIZE: TwoSidedThresholds = TwoSidedThresholds {
    low: mt(5.0, 4.0, 3.0, 1.0),
    high: mt(20.0, 50.0, 100.0, 200.0),
};

/// Default thresholds, tuned on empirical observations of healthy codebases.
const DEFAULT_THRESHOLDS: ThresholdsConfig = ThresholdsConfig {
    function_size: DEFAULT_FUNCTION_SIZE,
    cognitive: mt(5.0, 10.0, 15.0, 25.0),
    duplication_pct: mt(3.0, 5.0, 10.0, 20.0),
    // Lower-is-worse: fields are the LOW boundary of each bucket.
    line_cov: mt(90.0, 80.0, 70.0, 60.0),
    uncov_branches: mt(1.0, 3.0, 6.0, 10.0),
};

impl Default for ThresholdsConfig {
    fn default() -> Self {
        DEFAULT_THRESHOLDS
    }
}

impl ThresholdsConfig {
    /// Threshold tables keyed by canonical metric name, derived from the
    /// config's own serde keys so there is no separate name→field registry
    /// to maintain. `function_size` is two-sided and not included; read
    /// `self.function_size.low/high` directly.
    pub fn by_name(
        &self,
    ) -> std::collections::HashMap<String, MetricThresholds> {
        let serde_json::Value::Object(map) =
            serde_json::to_value(self).expect("thresholds serialize")
        else {
            unreachable!("ThresholdsConfig serializes to an object");
        };
        map.into_iter()
            .filter_map(|(key, v)| {
                // function_size's two-sided shape fails this parse and
                // drops out, as intended.
                Some((key, serde_json::from_value(v).ok()?))
            })
            .collect()
    }

    /// Get thresholds for a single metric by canonical name.
    pub fn get(&self, name: &str) -> Option<MetricThresholds> {
        self.by_name().remove(name)
    }
}

/// Canonical metric names — the identifiers shown by `mdlr metrics ls`,
/// printed in the `metric` column / JSON keys, and accepted in
/// `disabled_metrics`. The single source of truth for which names are valid.
pub const METRIC_NAMES: &[&str] = &[
    "function_size",
    "cognitive",
    "duplication_pct",
    "line_cov",
    "uncov_branches",
];

/// Copy-paste detection settings for `duplication_pct`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CpdConfig {
    /// Fewest tokens a copied block, and a unit's share of it, must have to
    /// count (default: 50).
    pub min_tokens: usize,
}

impl Default for CpdConfig {
    fn default() -> Self {
        Self { min_tokens: 50 }
    }
}

/// Main configuration struct
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub thresholds: ThresholdsConfig,
    #[serde(default)]
    pub cpd: CpdConfig,
    /// Canonical metric names to suppress from `check` output. Disabling is an
    /// output-control concern: bundled compute passes still run, but the
    /// copy-paste and coverage passes are skipped when their metrics are
    /// disabled.
    #[serde(default)]
    pub disabled_metrics: Vec<String>,
}

impl Config {
    /// Whether a metric (by canonical name) is disabled in this config.
    pub fn is_disabled(&self, metric: &str) -> bool {
        self.disabled_metrics.iter().any(|m| m == metric)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_threshold_evaluation() {
        let thresholds = MetricThresholds {
            excellent: 0.5,
            good: 1.0,
            fair: 1.5,
            poor: 2.0,
        };

        assert_eq!(thresholds.evaluate(0.3), Bucket::Excellent);
        assert_eq!(thresholds.evaluate(0.5), Bucket::Good);
        assert_eq!(thresholds.evaluate(0.7), Bucket::Good);
        assert_eq!(thresholds.evaluate(1.0), Bucket::Fair);
        assert_eq!(thresholds.evaluate(1.3), Bucket::Fair);
        assert_eq!(thresholds.evaluate(1.5), Bucket::Poor);
        assert_eq!(thresholds.evaluate(1.8), Bucket::Poor);
        assert_eq!(thresholds.evaluate(2.0), Bucket::Critical);
        assert_eq!(thresholds.evaluate(5.0), Bucket::Critical);
    }

    #[test]
    fn two_sided_evaluate_takes_worse_bucket() {
        let t = DEFAULT_FUNCTION_SIZE;
        // Low side: 5+ excellent, 4 good, 3 fair, <=2 poor (critical
        // unreachable since size >= 1).
        assert_eq!(t.evaluate(1.0), Bucket::Poor);
        assert_eq!(t.evaluate(2.0), Bucket::Poor);
        assert_eq!(t.evaluate(3.0), Bucket::Fair);
        assert_eq!(t.evaluate(4.0), Bucket::Good);
        assert_eq!(t.evaluate(5.0), Bucket::Excellent);
        // High side unchanged.
        assert_eq!(t.evaluate(19.0), Bucket::Excellent);
        assert_eq!(t.evaluate(50.0), Bucket::Fair);
        assert_eq!(t.evaluate(250.0), Bucket::Critical);
    }

    #[test]
    fn two_sided_parses_flat_form_as_high_side() {
        let t: TwoSidedThresholds = serde_yaml::from_str(
            "excellent: 10\ngood: 30\nfair: 60\npoor: 120\n",
        )
        .unwrap();
        assert_eq!(t.high.excellent, 10.0);
        assert_eq!(t.high.poor, 120.0);
        // Low side falls back to defaults.
        assert_eq!(t.low.excellent, 5.0);
        assert_eq!(t.low.poor, 1.0);
    }

    #[test]
    fn two_sided_parses_split_form() {
        let t: TwoSidedThresholds = serde_yaml::from_str(
            "low:\n  excellent: 6\n  good: 5\n  fair: 4\n  poor: 2\nhigh:\n  excellent: 25\n  good: 60\n  fair: 120\n  poor: 240\n",
        )
        .unwrap();
        assert_eq!(t.low.excellent, 6.0);
        assert_eq!(t.high.excellent, 25.0);
    }

    #[test]
    fn two_sided_split_form_allows_one_side() {
        let t: TwoSidedThresholds = serde_yaml::from_str(
            "low:\n  excellent: 6\n  good: 5\n  fair: 4\n  poor: 2\n",
        )
        .unwrap();
        assert_eq!(t.low.excellent, 6.0);
        // High side falls back to defaults.
        assert_eq!(t.high.excellent, 20.0);
    }

    #[test]
    fn test_default_config() {
        let config = Config::default();
        assert_eq!(config.thresholds.cognitive.excellent, 5.0);
        assert!(config.disabled_metrics.is_empty());
    }

    #[test]
    fn test_is_disabled() {
        let config = Config {
            disabled_metrics: vec![
                "cognitive".to_string(),
                "line_cov".to_string(),
            ],
            ..Default::default()
        };
        assert!(config.is_disabled("cognitive"));
        assert!(config.is_disabled("line_cov"));
        assert!(!config.is_disabled("function_size"));
    }

    #[test]
    fn metric_names_cover_all_thresholds() {
        // Every threshold-backed metric name must be a recognized canonical
        // name so it can be disabled.
        let config = Config::default();
        for name in config.thresholds.by_name().keys() {
            assert!(METRIC_NAMES.contains(&name.as_str()), "missing {name}");
        }
    }
}
