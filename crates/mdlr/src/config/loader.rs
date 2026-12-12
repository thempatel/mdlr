use super::types::{Config, METRIC_NAMES};
use anyhow::Result;
use std::fs;
use std::path::Path;

/// Load configuration from .mdlr/config.yaml at the given project root.
/// Returns default config if no file is found.
pub fn load_from_dir(root: &Path) -> Result<Config> {
    let config_path = root.join(".mdlr").join("config.yaml");
    if config_path.exists() {
        let contents = fs::read_to_string(&config_path)?;
        let config: Config = serde_yaml::from_str(&contents)?;
        warn_unknown_disabled_metrics(&config);
        Ok(config)
    } else {
        Ok(Config::default())
    }
}

/// Warn (and otherwise ignore) entries in `disabled_metrics` that don't name a
/// known metric — a typo leaves the metric enabled, so surface it on stderr.
fn warn_unknown_disabled_metrics(config: &Config) {
    for name in &config.disabled_metrics {
        if !METRIC_NAMES.contains(&name.as_str()) {
            eprintln!(
                "warning: unknown metric '{name}' in disabled_metrics (ignored). Run 'mdlr metrics ls' to see available metrics."
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    /// Write `.mdlr/config.yaml` under `root` with the given contents.
    fn write_config(root: &Path, yaml: &str) {
        let config_dir = root.join(".mdlr");
        fs::create_dir_all(&config_dir).unwrap();
        fs::write(config_dir.join("config.yaml"), yaml).unwrap();
    }

    #[test]
    fn test_load_default_when_no_config() {
        let temp = TempDir::new().unwrap();
        let config = load_from_dir(temp.path()).unwrap();
        assert_eq!(config.thresholds.cognitive.excellent, 5.0);
    }

    #[test]
    fn test_load_from_current_dir() {
        let temp = TempDir::new().unwrap();
        write_config(
            temp.path(),
            r#"
thresholds:
  cognitive:
    excellent: 3
    good: 8
    fair: 12
    poor: 18
"#,
        );

        let config = load_from_dir(temp.path()).unwrap();
        assert_eq!(config.thresholds.cognitive.excellent, 3.0);
        // Defaults still work for unspecified fields
        assert_eq!(config.thresholds.function_size.high.excellent, 20.0);
    }

    #[test]
    fn test_load_disabled_metrics() {
        let temp = TempDir::new().unwrap();
        write_config(
            temp.path(),
            r#"
disabled_metrics:
  - cognitive
  - uncov_branches
"#,
        );

        let config = load_from_dir(temp.path()).unwrap();
        assert!(config.is_disabled("cognitive"));
        assert!(config.is_disabled("uncov_branches"));
        assert!(!config.is_disabled("function_size"));
    }

    #[test]
    fn test_load_ignores_unknown_metric_keys() {
        // Configs may name metrics this build does not compute, in
        // `thresholds`, in `disabled_metrics`, and as their own sections
        // (`display`, `hub`, `inlined`); they load and are ignored.
        let temp = TempDir::new().unwrap();
        write_config(
            temp.path(),
            r#"
thresholds:
  lcom:
    excellent: 2
    good: 3
    fair: 4
    poor: 5
  cyclomatic:
    excellent: 4
    good: 8
    fair: 16
    poor: 24
  params: { excellent: 3, good: 5, fair: 7, poor: 10 }
  max_scope: { excellent: 15, good: 30, fair: 50, poor: 100 }
  fan_in_max: { excellent: 3, good: 5, fair: 10, poor: 15 }
  fan_in_mean: { excellent: 0.5, good: 1, fair: 2, poor: 3 }
  fan_out_max: { excellent: 3, good: 5, fair: 8, poor: 12 }
  fan_out_mean: { excellent: 0.5, good: 1, fair: 2, poor: 3 }
  dag_density: { excellent: 0.5, good: 1, fair: 1.5, poor: 2 }
  methods_per_struct: { excellent: 5, good: 10, fair: 15, poor: 25 }
  file_loc: { excellent: 200, good: 400, fair: 600, poor: 1000 }
  inlined_size: { excellent: 20, good: 50, fair: 100, poor: 200 }
  cognitive:
    excellent: 4
    good: 8
    fair: 12
    poor: 20
display:
  mode: label
hub:
  min_fan_in: 10
  min_fan_out: 3
inlined:
  min_exclusive_fanout: 3
disabled_metrics:
  - lcom
  - cyclomatic
  - fan_out
  - params
  - max_scope
  - fan_in
  - methods_per_struct
  - file_loc
  - dag_density
  - inlined_size
"#,
        );

        let config = load_from_dir(temp.path()).unwrap();
        assert_eq!(config.thresholds.cognitive.excellent, 4.0);
        for name in [
            "lcom",
            "cyclomatic",
            "params",
            "max_scope",
            "fan_in",
            "fan_out",
            "dag_density",
            "methods_per_struct",
            "file_loc",
            "inlined_size",
        ] {
            assert!(config.thresholds.get(name).is_none(), "{name}");
        }
        assert!(!config.is_disabled("cognitive"));
        assert!(!config.is_disabled("function_size"));
    }

    #[test]
    fn test_load_cpd_min_tokens() {
        let temp = TempDir::new().unwrap();
        write_config(temp.path(), "cpd:\n  min_tokens: 75\n");
        assert_eq!(load_from_dir(temp.path()).unwrap().cpd.min_tokens, 75);
        let temp = TempDir::new().unwrap();
        write_config(temp.path(), "disabled_metrics: []\n");
        assert_eq!(load_from_dir(temp.path()).unwrap().cpd.min_tokens, 50);
    }

    #[test]
    fn test_load_from_dir_does_not_search_parents() {
        let temp = TempDir::new().unwrap();
        write_config(
            temp.path(),
            r#"
thresholds:
  cognitive:
    excellent: 2
    good: 4
    fair: 6
    poor: 8
"#,
        );

        let child_dir = temp.path().join("child").join("grandchild");
        fs::create_dir_all(&child_dir).unwrap();

        // Should return default because child_dir has no .mdlr/config.yaml
        let config = load_from_dir(&child_dir).unwrap();
        assert_eq!(config.thresholds.cognitive.excellent, 5.0); // default
    }
}
