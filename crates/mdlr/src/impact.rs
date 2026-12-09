//! `mdlr impact`: trace the callers of changed Units up to the units nothing
//! in the graph calls (entry points, or units called in ways the graph can't
//! see), so a reviewer gets every area a change can reach and can notice the
//! ones they didn't expect.

use anyhow::{Result, bail};
use serde::Serialize;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use crate::check::{CheckContext, run_extractors};
use crate::check_scope::{
    CheckFilter, describe_scope, load_filtered_units, resolve_check_filter,
};
use crate::cli::OutputFormat;
use mdlr_core::{EdgeKind, Graph, Unit, UnitKind};

#[derive(Serialize)]
pub(crate) struct ImpactReport {
    scope: String,
    changed: Vec<String>,
    areas: Vec<Area>,
    gaps: Vec<Gap>,
    graph: Subgraph,
}

/// One root reached by walking callers up from the changed units.
#[derive(Serialize)]
struct Area {
    root: String,
    file: String,
    /// The root's file is part of the change itself.
    in_diff: bool,
    /// Shortest call chain from the root down to a changed unit.
    chain: Vec<String>,
    /// Every changed unit this root reaches.
    reaches: Vec<String>,
}

/// A unit whose callers or users the graph may be missing.
#[derive(Serialize)]
struct Gap {
    id: String,
    reason: &'static str,
}

#[derive(Serialize)]
struct Subgraph {
    nodes: Vec<Node>,
    edges: Vec<CallEdge>,
}

#[derive(Serialize)]
struct Node {
    id: String,
    file: String,
    /// Call hops from the nearest changed unit (0 = changed).
    depth: usize,
}

#[derive(Serialize)]
struct CallEdge {
    from: String,
    to: String,
}

const GAP_METHOD_ROOT: &str = "method with no callers in the graph: it may be called through a trait or dynamic dispatch";
const GAP_PARTIAL: &str =
    "extraction was incomplete for this unit: callers may be missing";
const GAP_TYPE: &str =
    "struct: code that uses the type (not through calls) is not traced";
const GAP_MODULE: &str = "module: top-level code is not traced";

/// Call edges in both directions, restricted to units in the graph.
struct CallIndex<'a> {
    units: HashMap<&'a str, &'a Unit>,
    callers: HashMap<&'a str, BTreeSet<&'a str>>,
    callees: HashMap<&'a str, BTreeSet<&'a str>>,
}

impl<'a> CallIndex<'a> {
    fn new(graph: &'a Graph) -> Self {
        let units: HashMap<&str, &Unit> =
            graph.units.iter().map(|u| (u.id.as_str(), u)).collect();
        let mut callers: HashMap<&str, BTreeSet<&str>> = HashMap::new();
        let mut callees: HashMap<&str, BTreeSet<&str>> = HashMap::new();
        for e in &graph.edges {
            if e.kind != EdgeKind::Calls
                || !units.contains_key(e.from.as_str())
                || !units.contains_key(e.to.as_str())
            {
                continue;
            }
            callers.entry(&e.to).or_default().insert(&e.from);
            callees.entry(&e.from).or_default().insert(&e.to);
        }
        CallIndex { units, callers, callees }
    }

    fn callers_of(&self, id: &str) -> impl Iterator<Item = &'a str> + '_ {
        self.callers.get(id).into_iter().flatten().copied()
    }

    fn callees_of(&self, id: &str) -> impl Iterator<Item = &'a str> + '_ {
        self.callees.get(id).into_iter().flatten().copied()
    }

    fn file_of(&self, id: &str) -> String {
        self.units[id].file.to_string_lossy().to_string()
    }
}

/// Result of walking callers up from the changed units: each reached unit's
/// distance from the nearest changed unit, and the next hop toward it.
struct Walk<'a> {
    depth: HashMap<&'a str, usize>,
    toward: HashMap<&'a str, &'a str>,
}

fn walk_callers<'a>(index: &CallIndex<'a>, starts: &[&'a str]) -> Walk<'a> {
    let mut depth = HashMap::new();
    let mut toward = HashMap::new();
    let mut queue = VecDeque::new();
    for &s in starts {
        depth.insert(s, 0);
        queue.push_back(s);
    }
    while let Some(n) = queue.pop_front() {
        let d = depth[n];
        for c in index.callers_of(n) {
            if !depth.contains_key(c) {
                depth.insert(c, d + 1);
                toward.insert(c, n);
                queue.push_back(c);
            }
        }
    }
    Walk { depth, toward }
}

impl<'a> Walk<'a> {
    /// Root first, ending at the nearest changed unit.
    fn chain(&self, root: &'a str) -> Vec<String> {
        let mut chain = vec![root.to_string()];
        let mut cur = root;
        while let Some(&next) = self.toward.get(cur) {
            chain.push(next.to_string());
            cur = next;
        }
        chain
    }

    /// Changed units reachable from `root` through reached units.
    fn reaches(
        &self,
        index: &CallIndex<'a>,
        root: &'a str,
        changed: &HashSet<&str>,
    ) -> Vec<String> {
        let mut seen = HashSet::from([root]);
        let mut stack = vec![root];
        let mut found = BTreeSet::new();
        while let Some(n) = stack.pop() {
            if changed.contains(n) {
                found.insert(n.to_string());
            }
            for c in index.callees_of(n) {
                if self.depth.contains_key(c) && seen.insert(c) {
                    stack.push(c);
                }
            }
        }
        found.into_iter().collect()
    }
}

/// Build the impact report for `changed` unit IDs. `diff_files` holds the
/// unit `file` strings that count as part of the change.
pub(crate) fn compute_impact(
    graph: &Graph,
    changed: &BTreeSet<String>,
    diff_files: &HashSet<String>,
    scope: String,
) -> ImpactReport {
    let index = CallIndex::new(graph);
    let mut gaps = Vec::new();

    // Structs and modules aren't call targets in practice; tracing them would
    // only add one-unit areas, so they are reported as gaps instead.
    let mut starts = Vec::new();
    for id in changed {
        let Some(unit) = index.units.get(id.as_str()) else { continue };
        match unit.kind {
            UnitKind::Struct => {
                gaps.push(Gap { id: id.clone(), reason: GAP_TYPE })
            }
            UnitKind::Module => {
                gaps.push(Gap { id: id.clone(), reason: GAP_MODULE })
            }
            UnitKind::Function | UnitKind::Method => {
                starts.push(unit.id.as_str())
            }
        }
    }
    let changed_set: HashSet<&str> = starts.iter().copied().collect();
    let walk = walk_callers(&index, &starts);

    let mut reached: Vec<&str> = walk.depth.keys().copied().collect();
    reached.sort_by_key(|id| (walk.depth[id], *id));

    let mut roots: Vec<&str> = reached
        .iter()
        .copied()
        .filter(|id| index.callers_of(id).next().is_none())
        .collect();

    let mut areas = Vec::new();
    let mut covered: HashSet<String> = HashSet::new();
    for &root in &roots {
        let reaches = walk.reaches(&index, root, &changed_set);
        covered.extend(reaches.iter().cloned());
        areas.push(new_area(
            &index,
            root,
            walk.chain(root),
            reaches,
            diff_files,
        ));
    }
    // A changed unit whose callers only form a cycle reaches no root; give it
    // its own area so it isn't dropped.
    for &id in &starts {
        if !covered.contains(id) {
            roots.push(id);
            let only = vec![id.to_string()];
            areas.push(new_area(&index, id, only.clone(), only, diff_files));
        }
    }
    areas.sort_by(|a, b| {
        (a.in_diff, &a.file, &a.root).cmp(&(b.in_diff, &b.file, &b.root))
    });

    for &root in &roots {
        if index.units[root].kind == UnitKind::Method {
            gaps.push(Gap { id: root.to_string(), reason: GAP_METHOD_ROOT });
        }
    }
    for &id in &reached {
        if index.units[id].partial {
            gaps.push(Gap { id: id.to_string(), reason: GAP_PARTIAL });
        }
    }

    let nodes = reached
        .iter()
        .map(|&id| Node {
            id: id.to_string(),
            file: index.file_of(id),
            depth: walk.depth[id],
        })
        .collect();
    let mut edges: Vec<CallEdge> = reached
        .iter()
        .flat_map(|&to| {
            index.callers_of(to).map(move |from| CallEdge {
                from: from.to_string(),
                to: to.to_string(),
            })
        })
        .collect();
    edges.sort_by(|a, b| (&a.from, &a.to).cmp(&(&b.from, &b.to)));

    ImpactReport {
        scope,
        changed: changed.iter().cloned().collect(),
        areas,
        gaps,
        graph: Subgraph { nodes, edges },
    }
}

fn new_area(
    index: &CallIndex,
    root: &str,
    chain: Vec<String>,
    reaches: Vec<String>,
    diff_files: &HashSet<String>,
) -> Area {
    let file = index.file_of(root);
    Area {
        root: root.to_string(),
        in_diff: diff_files.contains(&file),
        file,
        chain,
        reaches,
    }
}

fn render_text(report: &ImpactReport) -> String {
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
        let first = group[0];
        let tag = if first.in_diff { "  (in diff)" } else { "" };
        if group.len() == 1 {
            out.push_str(&format!(
                "\n{}  [{}]{tag}\n",
                first.root, first.file
            ));
            out.push_str(&format!("  {}\n", first.root));
        } else {
            out.push_str(&format!(
                "\n{} areas in [{}]{tag}, all with the same path below them:\n",
                group.len(),
                first.file
            ));
            for area in &group {
                out.push_str(&format!("  {}\n", area.root));
            }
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
    if !report.gaps.is_empty() {
        out.push_str("\nGaps (callers or users the graph may be missing):\n");
        let mut by_reason: Vec<(&str, Vec<&str>)> = Vec::new();
        for gap in &report.gaps {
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
    out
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

/// Select the units to trace for an explicit symbol or path target.
fn select_target(
    filter: &CheckFilter,
    graph: &Graph,
    root: &std::path::Path,
) -> Result<BTreeSet<String>> {
    let ids: BTreeSet<String> = match filter {
        CheckFilter::Symbol(s) => graph
            .units
            .iter()
            .filter(|u| u.id == *s)
            .map(|u| u.id.clone())
            .collect(),
        CheckFilter::Path(p) => graph
            .units
            .iter()
            .filter(|u| p.matches(&root.join(&u.file)))
            .map(|u| u.id.clone())
            .collect(),
        CheckFilter::None => bail!(
            "No changes to trace: the working tree is clean on main/master. Pass a symbol, file, or directory to trace instead."
        ),
        CheckFilter::Diff(_) => {
            unreachable!("diff scope is handled by caller")
        }
    };
    if ids.is_empty() {
        bail!(
            "No units found for the target. Run 'mdlr ls' to see available symbols."
        );
    }
    Ok(ids)
}

pub fn handle_impact(
    target: Option<String>,
    format: OutputFormat,
    quiet: bool,
    explicit_root: Option<&std::path::Path>,
) -> Result<()> {
    let ctx = CheckContext::new(explicit_root, quiet)?;
    let filter = resolve_check_filter(
        target.as_deref(),
        false,
        &ctx.cwd,
        ctx.store.root(),
    )?;

    run_extractors(&ctx, &ctx.progress);
    let spinner = ctx.progress.start_spinner("Loading cache");
    // Every unit is loaded (non-diff filters would drop callers outside the
    // target); diff mode also returns its Changed Units.
    let load_filter = match &filter {
        CheckFilter::Diff(_) => &filter,
        _ => &CheckFilter::None,
    };
    let (_, units, _, scope) =
        load_filtered_units(&ctx.store, load_filter, None, ctx.generation_id)?;
    spinner.finish();
    let graph = mdlr_core::build(units);

    let (changed, diff_files) = match &scope {
        Some(s) => (s.unit_ids.iter().cloned().collect(), s.files.clone()),
        None => {
            let ids = select_target(&filter, &graph, ctx.store.root())?;
            let files = graph
                .units
                .iter()
                .filter(|u| ids.contains(&u.id))
                .map(|u| u.file.to_string_lossy().to_string())
                .collect();
            (ids, files)
        }
    };
    let scope_line = describe_scope(&filter, scope.as_ref()).description;
    let report = compute_impact(&graph, &changed, &diff_files, scope_line);

    match format {
        OutputFormat::Json => {
            println!("{}", serde_json::to_string_pretty(&report)?)
        }
        OutputFormat::Text => print!("{}", render_text(&report)),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdlr_core::{Edge, Span};
    use std::path::PathBuf;

    fn unit(id: &str, kind: UnitKind, file: &str) -> Unit {
        Unit {
            id: id.to_string(),
            kind,
            file: PathBuf::from(file),
            span: Span {
                start_line: 1,
                start_col: 0,
                end_line: 2,
                end_col: 0,
            },
            reads: vec![],
            writes: vec![],
            calls: vec![],
            tags: vec![],
            params: 0,
            branches: 0,
            max_scope_lines: 0,
            parent: None,
            cognitive_complexity: 0,
            partial: false,
        }
    }

    fn graph(units: Vec<Unit>, calls: &[(&str, &str)]) -> Graph {
        Graph {
            units,
            edges: calls
                .iter()
                .map(|(f, t)| Edge {
                    from: f.to_string(),
                    to: t.to_string(),
                    kind: EdgeKind::Calls,
                })
                .collect(),
        }
    }

    fn run(g: &Graph, changed: &[&str], diff_files: &[&str]) -> ImpactReport {
        compute_impact(
            g,
            &changed.iter().map(|s| s.to_string()).collect(),
            &diff_files.iter().map(|s| s.to_string()).collect(),
            "test".to_string(),
        )
    }

    fn f(id: &str, file: &str) -> Unit {
        unit(id, UnitKind::Function, file)
    }

    #[test]
    fn traces_callers_to_roots_with_shortest_chain() {
        // main -> a -> c (changed); main -> c; other -> b -> c
        let g = graph(
            vec![
                f("main", "m.rs"),
                f("a", "a.rs"),
                f("b", "b.rs"),
                f("c", "c.rs"),
                f("other", "o.rs"),
            ],
            &[
                ("main", "a"),
                ("a", "c"),
                ("main", "c"),
                ("other", "b"),
                ("b", "c"),
            ],
        );
        let r = run(&g, &["c"], &["c.rs"]);
        let roots: Vec<_> = r.areas.iter().map(|a| a.root.as_str()).collect();
        assert_eq!(roots, ["main", "other"]);
        assert_eq!(r.areas[0].chain, ["main", "c"]);
        assert_eq!(r.areas[1].chain, ["other", "b", "c"]);
        assert_eq!(r.graph.nodes.len(), 5);
        assert!(r.gaps.is_empty());
    }

    #[test]
    fn areas_outside_the_diff_come_first() {
        let g = graph(
            vec![f("z_far", "z.rs"), f("a_near", "c.rs"), f("c", "c.rs")],
            &[("z_far", "c"), ("a_near", "c")],
        );
        let r = run(&g, &["c"], &["c.rs"]);
        assert_eq!(r.areas[0].root, "z_far");
        assert!(!r.areas[0].in_diff);
        assert!(r.areas[1].in_diff);
    }

    #[test]
    fn changed_unit_with_no_callers_is_its_own_area() {
        let g = graph(vec![f("c", "c.rs")], &[]);
        let r = run(&g, &["c"], &["c.rs"]);
        assert_eq!(r.areas.len(), 1);
        assert_eq!(r.areas[0].chain, ["c"]);
    }

    #[test]
    fn reaches_lists_every_changed_unit_under_a_root() {
        let g = graph(
            vec![f("main", "m.rs"), f("c1", "c.rs"), f("c2", "c.rs")],
            &[("main", "c1"), ("main", "c2")],
        );
        let r = run(&g, &["c1", "c2"], &["c.rs"]);
        assert_eq!(r.areas.len(), 1);
        assert_eq!(r.areas[0].reaches, ["c1", "c2"]);
    }

    #[test]
    fn caller_cycle_without_root_still_reported() {
        let g = graph(
            vec![f("a", "a.rs"), f("b", "b.rs")],
            &[("a", "b"), ("b", "a")],
        );
        let r = run(&g, &["a"], &["a.rs"]);
        assert_eq!(r.areas.len(), 1);
        assert_eq!(r.areas[0].root, "a");
    }

    #[test]
    fn gaps_flag_method_roots_structs_and_partial_units() {
        let mut caller = f("caller", "x.rs");
        caller.partial = true;
        let g = graph(
            vec![
                unit("T::fmt", UnitKind::Method, "t.rs"),
                unit("T", UnitKind::Struct, "t.rs"),
                caller,
                f("c", "c.rs"),
            ],
            &[("T::fmt", "c"), ("caller", "c")],
        );
        let r = run(&g, &["c", "T"], &["c.rs", "t.rs"]);
        let gaps: Vec<_> =
            r.gaps.iter().map(|g| (g.id.as_str(), g.reason)).collect();
        assert!(gaps.contains(&("T", GAP_TYPE)));
        assert!(gaps.contains(&("T::fmt", GAP_METHOD_ROOT)));
        assert!(gaps.contains(&("caller", GAP_PARTIAL)));
        // The struct itself is not traced as an area.
        assert!(r.areas.iter().all(|a| a.root != "T"));
    }

    #[test]
    fn text_groups_areas_that_share_their_path() {
        // t1 and t2 reach `target` through `helper`; t3 reaches it directly,
        // and `other` is in a different file.
        let g = graph(
            vec![
                f("t1", "tests.rs"),
                f("t2", "tests.rs"),
                f("t3", "tests.rs"),
                f("helper", "tests.rs"),
                f("other", "main.rs"),
                f("target", "lib.rs"),
            ],
            &[
                ("t1", "helper"),
                ("t2", "helper"),
                ("helper", "target"),
                ("t3", "target"),
                ("other", "target"),
            ],
        );
        let report = run(&g, &["target"], &[]);
        let groups = group_areas(&report.areas);
        let roots: Vec<Vec<&str>> = groups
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
