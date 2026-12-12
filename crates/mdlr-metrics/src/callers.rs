use mdlr_core::Graph;
use std::collections::HashMap;

/// Number of incoming graph edges per unit id. Every unit has an entry, so a
/// unit nothing in the graph calls maps to 0.
#[tracing::instrument(name = "compute_caller_counts", skip_all)]
pub fn caller_counts(graph: &Graph) -> HashMap<String, usize> {
    let mut counts: HashMap<String, usize> =
        graph.units.iter().map(|u| (u.id.clone(), 0)).collect();
    for edge in &graph.edges {
        *counts.entry(edge.to.clone()).or_insert(0) += 1;
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdlr_core::{Edge, Span, Unit, UnitKind};
    use std::path::PathBuf;

    fn make_unit(id: &str) -> Unit {
        Unit {
            id: id.to_string(),
            kind: UnitKind::Function,
            file: PathBuf::from("test.rs"),
            span: Span {
                start_line: 1,
                start_col: 0,
                end_line: 1,
                end_col: 0,
            },
            calls: vec![],
            parent: None,
            cognitive_complexity: 0,
            partial: false,
            forwards_to_super: false,
        }
    }

    fn call(from: &str, to: &str) -> Edge {
        Edge { from: from.to_string(), to: to.to_string() }
    }

    #[test]
    fn counts_incoming_edges() {
        let mut graph = Graph::new();
        for id in ["a", "b", "c", "shared"] {
            graph.add_unit(make_unit(id));
        }
        graph.add_edge(call("a", "b"));
        graph.add_edge(call("a", "shared"));
        graph.add_edge(call("b", "shared"));
        graph.add_edge(call("c", "shared"));

        let counts = caller_counts(&graph);
        assert_eq!(counts["a"], 0);
        assert_eq!(counts["b"], 1);
        assert_eq!(counts["c"], 0);
        assert_eq!(counts["shared"], 3);
    }
}
