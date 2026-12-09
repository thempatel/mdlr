use anyhow::{bail, Context, Result};
use ra_ap_ide_db::RootDatabase;
use ra_ap_load_cargo::{
    load_workspace, LoadCargoConfig, ProcMacroServerChoice,
};
use ra_ap_paths::AbsPathBuf;
use ra_ap_project_model::{
    CargoConfig, CargoWorkspace, ManifestPath, Metadata, ProjectManifest,
    ProjectWorkspace, ProjectWorkspaceKind,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

/// Load the workspace members, linked to each other through their path
/// dependencies. External crates and the standard library are not loaded:
/// analysing them takes minutes on a large dependency tree, and calls into
/// them are never reported. Calls between members still resolve, because each
/// member can see the members it depends on.
pub fn load(workspace_dir: &Path) -> Result<(RootDatabase, ra_ap_vfs::Vfs)> {
    // `no_deps` keeps rust-analyzer from resolving the full dependency tree,
    // but it also drops every link between members, which are added back here.
    let cargo_config =
        CargoConfig { sysroot: None, no_deps: true, ..CargoConfig::default() };
    let load_config = LoadCargoConfig {
        load_out_dirs_from_check: false,
        with_proc_macro_server: ProcMacroServerChoice::None,
        prefill_caches: false,
    };

    let root = AbsPathBuf::assert_utf8(workspace_dir.to_path_buf());
    let manifest = ProjectManifest::discover_single(&root)?;
    let mut workspace =
        ProjectWorkspace::load(manifest, &cargo_config, &|_| {})?;

    if let ProjectWorkspaceKind::Cargo { cargo, .. } = &mut workspace.kind {
        let metadata = linked_metadata(cargo.manifest_path())?;
        *cargo = CargoWorkspace::new(
            metadata,
            cargo.manifest_path().clone(),
            cargo.env().clone(),
            false,
        );
    }

    let (db, vfs, _proc_macro) =
        load_workspace(workspace, &cargo_config.extra_env, &load_config)
            .context("Failed to load workspace")?;
    Ok((db, vfs))
}

/// `cargo metadata --no-deps` for the workspace, with a dependency graph that
/// holds only the edges between its members.
fn linked_metadata(manifest: &ManifestPath) -> Result<Metadata> {
    let output = Command::new("cargo")
        .args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--manifest-path",
        ])
        .arg(AsRef::<std::path::Path>::as_ref(manifest))
        .output()
        .context("Failed to run cargo metadata")?;
    if !output.status.success() {
        bail!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let mut metadata: Value = serde_json::from_slice(&output.stdout)
        .context("Failed to parse cargo metadata")?;
    let nodes = member_dependency_nodes(&metadata);
    metadata["resolve"] = json!({ "nodes": nodes, "root": null });
    serde_json::from_value(metadata).context("Failed to read cargo metadata")
}

/// One `resolve` node per package, listing the path dependencies that point at
/// another package in the same metadata.
fn member_dependency_nodes(metadata: &Value) -> Vec<Value> {
    let packages =
        metadata["packages"].as_array().map(Vec::as_slice).unwrap_or_default();

    // Package directory → (package id, library crate name).
    let libs_by_dir: HashMap<&str, (&Value, String)> = packages
        .iter()
        .filter_map(|pkg| {
            let dir = Path::new(pkg["manifest_path"].as_str()?)
                .parent()?
                .to_str()?;
            let lib = pkg["targets"].as_array()?.iter().find(|target| {
                target["kind"].as_array().is_some_and(|kinds| {
                    kinds.iter().any(|k| {
                        matches!(
                            k.as_str(),
                            Some("lib" | "rlib" | "proc-macro")
                        )
                    })
                })
            })?;
            Some((dir, (&pkg["id"], lib["name"].as_str()?.replace('-', "_"))))
        })
        .collect();

    packages
        .iter()
        .map(|pkg| {
            // A dependency listed twice (e.g. normal and dev) becomes one edge
            // with both kinds, as cargo reports it.
            let mut deps: Vec<(String, &Value, Vec<Value>)> = Vec::new();
            for dep in pkg["dependencies"].as_array().into_iter().flatten() {
                let Some((dep_id, lib_name)) =
                    dep["path"].as_str().and_then(|path| libs_by_dir.get(path))
                else {
                    continue;
                };
                let name = dep["rename"]
                    .as_str()
                    .map(|rename| rename.replace('-', "_"))
                    .unwrap_or_else(|| lib_name.clone());
                let kind = json!({ "kind": dep["kind"], "target": dep["target"] });
                match deps.iter_mut().find(|(_, id, _)| id == dep_id) {
                    Some((_, _, kinds)) => kinds.push(kind),
                    None => deps.push((name, dep_id, vec![kind])),
                }
            }
            json!({
                "id": pkg["id"],
                "dependencies": deps.iter().map(|(_, id, _)| id).collect::<Vec<_>>(),
                "deps": deps
                    .iter()
                    .map(|(name, id, kinds)| json!({ "name": name, "pkg": id, "dep_kinds": kinds }))
                    .collect::<Vec<_>>(),
                "features": [],
            })
        })
        .collect()
}
