//! Walk the callers of changed units up to the units nothing calls, and
//! build the impact report from what the walk reached.

use std::collections::{BTreeSet, HashSet};

use super::walk::{CallIndex, Walk, walk_callers};
use super::{Area, CallEdge, Gap, ImpactReport, Node, Subgraph};
use mdlr_core::{Graph, UnitKind};

const GAP_METHOD_ROOT: &str = "method with no callers in the graph: it may be called through a trait or dynamic dispatch";
const GAP_PARTIAL: &str =
    "extraction was incomplete for this unit: callers may be missing";
const GAP_TYPE: &str =
    "struct: code that uses the type (not through calls) is not traced";
const GAP_MODULE: &str = "module: top-level code is not traced";

/// Build the impact report for `changed` unit IDs. `diff_files` holds the
/// unit `file` strings that count as part of the change.
pub(super) fn compute_impact(
    graph: &Graph,
    changed: &BTreeSet<String>,
    diff_files: &HashSet<String>,
    scope: String,
) -> ImpactReport {
    let index = CallIndex::new(graph);
    let (starts, mut gaps) = split_changed(&index, changed);
    let walk = walk_callers(&index, &starts);

    let mut reached: Vec<&str> = walk.depth.keys().copied().collect();
    reached.sort_by_key(|id| (walk.depth[id], *id));

    let (areas, roots) =
        build_areas(&index, &walk, &reached, &starts, diff_files);
    gaps.extend(walk_gaps(&index, &roots, &reached));

    ImpactReport {
        scope,
        changed: changed.iter().cloned().collect(),
        areas,
        gaps,
        graph: subgraph(&index, &walk, &reached),
    }
}

/// The changed functions and methods to trace, and a gap for each changed
/// struct or module. Those aren't call targets in practice; tracing them would
/// only add one-unit areas.
fn split_changed<'a>(
    index: &CallIndex<'a>,
    changed: &BTreeSet<String>,
) -> (Vec<&'a str>, Vec<Gap>) {
    let mut starts = Vec::new();
    let mut gaps = Vec::new();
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
    (starts, gaps)
}

/// One area per reached unit with no callers, sorted with areas outside the
/// diff first. Also returns the roots, including changed units that only sit
/// in a caller cycle and so reach no root: each gets its own area so it isn't
/// dropped.
fn build_areas<'a>(
    index: &CallIndex<'a>,
    walk: &Walk<'a>,
    reached: &[&'a str],
    starts: &[&'a str],
    diff_files: &HashSet<String>,
) -> (Vec<Area>, Vec<&'a str>) {
    let changed: HashSet<&str> = starts.iter().copied().collect();
    let mut roots: Vec<&str> = reached
        .iter()
        .copied()
        .filter(|id| index.callers_of(id).next().is_none())
        .collect();

    let mut areas = Vec::new();
    let mut covered: HashSet<String> = HashSet::new();
    for &root in &roots {
        let reaches = walk.reaches(index, root, &changed);
        covered.extend(reaches.iter().cloned());
        areas.push(new_area(
            index,
            root,
            walk.chain(root),
            reaches,
            diff_files,
        ));
    }
    for &id in starts {
        if !covered.contains(id) {
            roots.push(id);
            let only = vec![id.to_string()];
            areas.push(new_area(index, id, only.clone(), only, diff_files));
        }
    }
    areas.sort_by(|a, b| {
        (a.in_diff, &a.file, &a.root).cmp(&(b.in_diff, &b.file, &b.root))
    });
    (areas, roots)
}

/// Gaps found by the walk: method roots (possibly called through a trait or
/// dynamic dispatch) and reached units whose extraction was incomplete.
fn walk_gaps(index: &CallIndex, roots: &[&str], reached: &[&str]) -> Vec<Gap> {
    let method_roots = roots
        .iter()
        .filter(|id| index.units[*id].kind == UnitKind::Method)
        .map(|id| Gap { id: id.to_string(), reason: GAP_METHOD_ROOT });
    let partial = reached
        .iter()
        .filter(|id| index.units[*id].partial)
        .map(|id| Gap { id: id.to_string(), reason: GAP_PARTIAL });
    method_roots.chain(partial).collect()
}

/// Every reached unit with its depth, and the call edges into them.
fn subgraph(index: &CallIndex, walk: &Walk, reached: &[&str]) -> Subgraph {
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
    Subgraph { nodes, edges }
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

#[cfg(test)]
mod tests {
    use super::*;
    use mdlr_core::{Edge, EdgeKind, Span, Unit};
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
}
