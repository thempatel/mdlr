//! Text output for `mdlr impact`.

use super::{Area, Gap, ImpactReport};

pub(super) fn render_text(report: &ImpactReport) -> String {
    let mut out = format!("scope: {}\n", report.scope);
    if report.changed.is_empty() {
        out.push_str("\nNo changed units.\n");
        return out;
    }
    let groups = group_areas(&report.areas);
    let shown = if groups.len() < report.areas.len() {
        format!(", shown in {} groups", groups.len())
    } else {
        String::new()
    };
    out.push_str(&format!(
        "\n{} changed unit(s) reach {} area(s){shown}. Areas outside the diff are listed first.\n",
        report.changed.len(),
        report.areas.len()
    ));
    for group in groups {
        render_group(&mut out, &group);
    }
    if !report.gaps.is_empty() {
        render_gaps(&mut out, &report.gaps);
    }
    out
}

/// One area, or several that share everything but their root: the roots, then
/// the chain below them and the other changed units they reach.
fn render_group(out: &mut String, group: &[&Area]) {
    let first = group[0];
    let tag = if first.in_diff { "  (in diff)" } else { "" };
    if let [only] = group {
        out.push_str(&format!("\n{}  [{}]{tag}\n", only.root, only.file));
    } else {
        out.push_str(&format!(
            "\n{} areas in [{}]{tag}, all with the same path below them:\n",
            group.len(),
            first.file
        ));
    }
    for area in group {
        out.push_str(&format!("  {}\n", area.root));
    }
    for id in first.chain.iter().skip(1) {
        out.push_str(&format!("  → {id}\n"));
    }
    let last = first.chain.last();
    let others: Vec<&str> = first
        .reaches
        .iter()
        .filter(|id| Some(*id) != last)
        .map(String::as_str)
        .collect();
    if !others.is_empty() {
        out.push_str(&format!("  also reaches: {}\n", others.join(", ")));
    }
}

/// Gaps grouped by reason, in the order each reason first appears.
fn render_gaps(out: &mut String, gaps: &[Gap]) {
    out.push_str("\nGaps (callers or users the graph may be missing):\n");
    let mut by_reason: Vec<(&str, Vec<&str>)> = Vec::new();
    for gap in gaps {
        match by_reason.iter_mut().find(|(r, _)| *r == gap.reason) {
            Some((_, ids)) => ids.push(&gap.id),
            None => by_reason.push((gap.reason, vec![&gap.id])),
        }
    }
    for (reason, ids) in by_reason {
        out.push_str(&format!("  {reason}:\n"));
        for id in ids {
            out.push_str(&format!("    {id}\n"));
        }
    }
}

/// Group areas that differ only in their root: same file, same diff status,
/// same chain below the root and same units reached. Printing the shared part
/// once keeps many similar areas (such as tests calling one helper) from
/// burying the rest. Groups keep the order of their first area.
fn group_areas(areas: &[Area]) -> Vec<Vec<&Area>> {
    let mut groups: Vec<Vec<&Area>> = Vec::new();
    for area in areas {
        let same = |other: &&Area| {
            other.in_diff == area.in_diff
                && other.file == area.file
                && other.chain.get(1..) == area.chain.get(1..)
                && other.reaches == area.reaches
        };
        match groups.iter_mut().find(|group| same(&group[0])) {
            Some(group) => group.push(area),
            None => groups.push(vec![area]),
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::impact::Subgraph;

    fn area(root: &str, file: &str, chain: &[&str]) -> Area {
        Area {
            root: root.to_string(),
            file: file.to_string(),
            in_diff: false,
            chain: chain.iter().map(|s| s.to_string()).collect(),
            reaches: vec!["target".to_string()],
        }
    }

    #[test]
    fn text_groups_areas_that_share_their_path() {
        // t1 and t2 reach `target` through `helper`; t3 reaches it directly,
        // and `other` is in a different file.
        let report = ImpactReport {
            scope: "test".to_string(),
            changed: vec!["target".to_string()],
            areas: vec![
                area("other", "main.rs", &["other", "target"]),
                area("t1", "tests.rs", &["t1", "helper", "target"]),
                area("t2", "tests.rs", &["t2", "helper", "target"]),
                area("t3", "tests.rs", &["t3", "target"]),
            ],
            gaps: vec![],
            graph: Subgraph { nodes: vec![], edges: vec![] },
        };
        let roots: Vec<Vec<&str>> = group_areas(&report.areas)
            .iter()
            .map(|group| group.iter().map(|a| a.root.as_str()).collect())
            .collect();
        assert_eq!(roots, vec![vec!["other"], vec!["t1", "t2"], vec!["t3"]]);

        let text = render_text(&report);
        assert!(text.contains("reach 4 area(s), shown in 3 groups"), "{text}");
        assert!(
            text.contains("2 areas in [tests.rs], all with the same path below them:\n  t1\n  t2\n  → helper\n  → target\n"),
            "{text}"
        );
    }
}
