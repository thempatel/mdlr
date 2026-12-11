//! Print the units and resolved call edges of a project as JSON, for comparing
//! extraction output across versions.
//!
//!     cargo run --release -p mdlr-extract --example dump_graph -- <root>

fn main() {
    let root = std::path::PathBuf::from(
        std::env::args().nth(1).expect("usage: dump_graph <root>"),
    );
    let root = root.canonicalize().expect("root exists");
    let started = std::time::Instant::now();
    let files = mdlr_extract::project_files(&root);
    let units: Vec<_> = mdlr_extract::extract(&root, &files)
        .into_iter()
        .flat_map(|f| f.units)
        .collect();
    let graph = mdlr_core::build(units);
    eprintln!(
        "{} units, {} edges in {:?}",
        graph.units.len(),
        graph.edges.len(),
        started.elapsed()
    );
    let units: Vec<_> = graph
        .units
        .iter()
        .map(|u| {
            serde_json::json!({"id": u.id, "kind": format!("{:?}", u.kind), "file": u.file,
                "start": u.span.start_line, "end": u.span.end_line,
                "cognitive": u.cognitive_complexity, "partial": u.partial, "calls": u.calls})
        })
        .collect();
    let edges: Vec<_> = graph.edges.iter().map(|e| [&e.from, &e.to]).collect();
    println!("{}", serde_json::json!({"units": units, "edges": edges}));
}
