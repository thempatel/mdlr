use mdlr_core::{Graph, UnitKind};
use std::collections::HashMap;

/// Complexity metrics for functions and methods
#[derive(Debug, Clone)]
pub struct ComplexityMetrics {
    /// Function/method size in lines of code
    pub size: DistributionMetrics,
    /// Cognitive complexity (nesting-aware, SonarSource formulation)
    pub cognitive: DistributionMetrics,
}

/// Sort direction for a distribution: which end of the value range is "worse".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortDirection {
    /// Higher values are worse (e.g. cognitive complexity). Worst-first = descending.
    #[default]
    Desc,
    /// Lower values are worse (e.g. line coverage %). Worst-first = ascending.
    Asc,
}

/// A distribution of usize values with summary statistics.
///
/// `distribution` is sorted worst-first per `sort_direction`, so consumers can
/// take the first N entries to get the top-N worst symbols regardless of which
/// end of the range is "bad".
#[derive(Debug, Clone)]
pub struct DistributionMetrics {
    pub max: usize,
    pub mean: f64,
    pub p90: usize,
    /// Entries sorted worst-first per `sort_direction`
    pub distribution: Vec<(String, usize)>,
    /// Which end of the value range is "worse"
    pub sort_direction: SortDirection,
}

impl ComplexityMetrics {
    #[tracing::instrument(name = "compute_complexity", skip_all)]
    pub fn compute(graph: &Graph) -> Self {
        Self::compute_with_progress(graph, |_| {})
    }

    pub fn compute_with_progress(
        graph: &Graph,
        on_progress: impl Fn(usize),
    ) -> Self {
        let mut sizes: HashMap<String, usize> = HashMap::new();
        let mut cognitive: HashMap<String, usize> = HashMap::new();

        for (i, unit) in graph.units.iter().enumerate() {
            on_progress(i);
            // Only compute complexity for functions and methods
            if unit.kind != UnitKind::Function && unit.kind != UnitKind::Method
            {
                continue;
            }

            // Size from span
            let size =
                unit.span.end_line.saturating_sub(unit.span.start_line) + 1;
            sizes.insert(unit.id.clone(), size);

            // Cognitive complexity
            cognitive.insert(unit.id.clone(), unit.cognitive_complexity);
        }

        Self {
            size: DistributionMetrics::from_counts(sizes),
            cognitive: DistributionMetrics::from_counts(cognitive),
        }
    }

    /// Check if there are any functions/methods to report on
    pub fn has_functions(&self) -> bool {
        !self.size.distribution.is_empty()
    }
}

impl DistributionMetrics {
    /// Build a distribution where higher values are worse (default).
    pub fn from_counts(counts: HashMap<String, usize>) -> Self {
        Self::from_counts_with_direction(counts, SortDirection::Desc)
    }

    /// Build a distribution with an explicit sort direction.
    pub fn from_counts_with_direction(
        counts: HashMap<String, usize>,
        sort_direction: SortDirection,
    ) -> Self {
        let mut distribution: Vec<_> = counts.into_iter().collect();
        match sort_direction {
            SortDirection::Desc => distribution
                .sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0))),
            SortDirection::Asc => distribution
                .sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0))),
        }

        let mut metrics =
            Self { max: 0, mean: 0.0, p90: 0, distribution, sort_direction };
        metrics.rebuild_aggregates();
        metrics
    }

    /// Drop every entry whose id is not in `keep`, then rebuild the
    /// aggregates so they describe the retained set. Used by diff-mode
    /// display scoping.
    pub fn retain_ids(&mut self, keep: &std::collections::HashSet<String>) {
        self.distribution.retain(|(id, _)| keep.contains(id));
        self.rebuild_aggregates();
    }

    /// Recompute max/mean/p90 from the current distribution.
    fn rebuild_aggregates(&mut self) {
        let values: Vec<usize> =
            self.distribution.iter().map(|(_, v)| *v).collect();
        self.max = values.iter().copied().max().unwrap_or(0);
        self.mean = if values.is_empty() {
            0.0
        } else {
            values.iter().sum::<usize>() as f64 / values.len() as f64
        };
        self.p90 = p90_boundary(values, self.sort_direction);
    }
}

/// The boundary cutting off the worst 10% of `values`, regardless of
/// direction: for `Desc` (higher = worse) that's the 90th percentile; for
/// `Asc` (lower = worse) it's the 10th. So the worst-10% threshold is always
/// reported on the metric's "worse" side of the distribution.
pub fn p90_boundary(
    mut values: Vec<usize>,
    direction: SortDirection,
) -> usize {
    if values.is_empty() {
        return 0;
    }
    values.sort_unstable();
    let percentile = match direction {
        SortDirection::Desc => 0.9,
        SortDirection::Asc => 0.1,
    };
    let idx = (values.len() as f64 * percentile).ceil() as usize;
    values[idx.max(1).min(values.len()) - 1]
}

impl std::fmt::Display for ComplexityMetrics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "Complexity Metrics")?;
        writeln!(f, "==================")?;
        writeln!(f)?;

        writeln!(
            f,
            "Function Size: max={} lines, mean={:.1}, p90={}",
            self.size.max, self.size.mean, self.size.p90
        )?;
        writeln!(
            f,
            "Cognitive:     max={}, mean={:.1}, p90={}",
            self.cognitive.max, self.cognitive.mean, self.cognitive.p90
        )?;

        self.fmt_largest_functions(f)
    }
}

impl ComplexityMetrics {
    fn fmt_largest_functions(
        &self,
        f: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        let large: Vec<_> = self
            .size
            .distribution
            .iter()
            .filter(|(_, s)| *s > 20)
            .take(10)
            .collect();
        if large.is_empty() {
            return Ok(());
        }
        writeln!(f)?;
        writeln!(f, "Largest Functions:")?;
        for (name, size) in large {
            writeln!(f, "  {} ({} lines)", name, size)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdlr_core::{Span, Unit};
    use std::path::PathBuf;

    fn make_function(id: &str, start: usize, end: usize) -> Unit {
        Unit {
            id: id.to_string(),
            kind: UnitKind::Function,
            file: PathBuf::from("test.rs"),
            span: Span {
                start_line: start,
                start_col: 0,
                end_line: end,
                end_col: 0,
            },
            reads: vec![],
            writes: vec![],
            calls: vec![],
            tags: vec![],
            parent: None,
            cognitive_complexity: 0,
            partial: false,
        }
    }

    #[test]
    fn test_size_metrics() {
        let mut graph = Graph::new();
        graph.add_unit(make_function("small", 1, 5)); // 5 lines
        graph.add_unit(make_function("medium", 10, 30)); // 21 lines
        graph.add_unit(make_function("large", 40, 100)); // 61 lines

        let metrics = ComplexityMetrics::compute(&graph);

        assert_eq!(metrics.size.max, 61);
        assert_eq!(metrics.size.distribution[0].0, "large");
        assert_eq!(metrics.size.distribution[0].1, 61);
    }

    fn make_function_with_cognitive(id: &str, cognitive: usize) -> Unit {
        let mut u = make_function(id, 1, 10);
        u.cognitive_complexity = cognitive;
        u
    }

    #[test]
    fn test_cognitive_metrics() {
        let mut graph = Graph::new();
        graph.add_unit(make_function_with_cognitive("flat", 3));
        graph.add_unit(make_function_with_cognitive("nested", 9));
        graph.add_unit(make_function_with_cognitive("simple", 0));

        let metrics = ComplexityMetrics::compute(&graph);

        assert_eq!(metrics.cognitive.max, 9);
        assert_eq!(metrics.cognitive.distribution[0].0, "nested");
        assert_eq!(metrics.cognitive.distribution[0].1, 9);
    }
}
