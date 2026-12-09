//! `mdlr impact`: trace the callers of changed Units up to the units nothing
//! in the graph calls (entry points, or units called in ways the graph can't
//! see), so a reviewer gets every area a change can reach and can notice the
//! ones they didn't expect.

mod render;
mod trace;
mod walk;

use anyhow::{Result, bail};
use serde::Serialize;
use std::collections::BTreeSet;

use crate::check::{CheckContext, run_extractors};
use crate::check_scope::{
    CheckFilter, describe_scope, load_filtered_units, resolve_check_filter,
};
use crate::cli::OutputFormat;
use mdlr_core::Graph;
use render::render_text;
use trace::compute_impact;

#[derive(Serialize)]
struct ImpactReport {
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
