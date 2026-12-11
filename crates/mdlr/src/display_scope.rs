//! Display-time scope filtering for diff mode.
//!
//! Metrics are always computed over the full project graph (so caller counts
//! include callers everywhere); diff mode then narrows what is *displayed* to
//! the Units whose spans overlap changed lines. After retaining the in-scope
//! entries, each distribution's aggregates (max/mean/p90) are rebuilt so they
//! describe the displayed scope.

use std::collections::HashSet;

use crate::check::ComputedMetrics;

/// The set of Units and files one diff-mode `check` run reports on.
pub(crate) struct DisplayScope {
    /// Units whose span overlaps a changed line (all overlapping Units,
    /// parents included).
    pub unit_ids: HashSet<String>,
    /// Files with any changed line, as Unit `file` strings.
    pub files: HashSet<String>,
    /// Count of changed source files in scope, for the scope header.
    pub touched_files: usize,
}

/// Filter every distribution in `computed` down to the scope and rebuild
/// aggregates. Caller counts and coverage anomaly counters stay project-wide.
pub(crate) fn apply(computed: &mut ComputedMetrics, scope: &DisplayScope) {
    let units = &scope.unit_ids;

    let c = &mut computed.complexity;
    for dm in [&mut c.size, &mut c.cognitive] {
        dm.retain_ids(units);
    }
    if let Some(dup) = computed.duplication.as_mut() {
        dup.retain_ids(units);
    }

    if let Some(cov) = computed.coverage.as_mut() {
        cov.line_cov.retain_ids(units);
        cov.uncov_branches.retain_ids(units);
    }
}
