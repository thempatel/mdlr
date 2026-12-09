//! The call graph seen from both ends, and a walk up the callers of a set of
//! units.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use mdlr_core::{EdgeKind, Graph, Unit};

/// Call edges in both directions, restricted to units in the graph.
pub(super) struct CallIndex<'a> {
    pub(super) units: HashMap<&'a str, &'a Unit>,
    callers: Adjacency<'a>,
    callees: Adjacency<'a>,
}

type Adjacency<'a> = HashMap<&'a str, BTreeSet<&'a str>>;

impl<'a> CallIndex<'a> {
    pub(super) fn new(graph: &'a Graph) -> Self {
        let mut index = CallIndex {
            units: graph.units.iter().map(|u| (u.id.as_str(), u)).collect(),
            callers: HashMap::new(),
            callees: HashMap::new(),
        };
        let calls = graph.edges.iter().filter(|e| e.kind == EdgeKind::Calls);
        for e in calls {
            let (from, to) = (e.from.as_str(), e.to.as_str());
            if index.units.contains_key(from) && index.units.contains_key(to) {
                index.callers.entry(to).or_default().insert(from);
                index.callees.entry(from).or_default().insert(to);
            }
        }
        index
    }

    pub(super) fn callers_of(
        &self,
        id: &str,
    ) -> impl Iterator<Item = &'a str> + use<'a, '_> {
        neighbors(&self.callers, id)
    }

    pub(super) fn callees_of(
        &self,
        id: &str,
    ) -> impl Iterator<Item = &'a str> + use<'a, '_> {
        neighbors(&self.callees, id)
    }

    pub(super) fn file_of(&self, id: &str) -> String {
        self.units[id].file.to_string_lossy().to_string()
    }
}

fn neighbors<'a, 'm>(
    adjacency: &'m Adjacency<'a>,
    id: &str,
) -> impl Iterator<Item = &'a str> + use<'a, 'm> {
    adjacency.get(id).into_iter().flatten().copied()
}

/// Result of walking callers up from the changed units: each reached unit's
/// distance from the nearest changed unit, and the next hop toward it.
pub(super) struct Walk<'a> {
    pub(super) depth: HashMap<&'a str, usize>,
    toward: HashMap<&'a str, &'a str>,
}

pub(super) fn walk_callers<'a>(
    index: &CallIndex<'a>,
    starts: &[&'a str],
) -> Walk<'a> {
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
    pub(super) fn chain(&self, root: &'a str) -> Vec<String> {
        let mut chain = vec![root.to_string()];
        let mut cur = root;
        while let Some(&next) = self.toward.get(cur) {
            chain.push(next.to_string());
            cur = next;
        }
        chain
    }

    /// Changed units reachable from `root` through reached units.
    pub(super) fn reaches(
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
