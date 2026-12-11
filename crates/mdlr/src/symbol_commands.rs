//! Symbol listing and retrieval command handlers.

use anyhow::{Result, bail};
use std::env;
use std::fs;
use std::path::Path;

use crate::cli::OutputFormat;
use crate::find_project_root;
use crate::path_scope::PathScope;
use crate::project::Project;
use mdlr_core::{Unit, UnitKind};

/// Parse the project and collect its units, optionally filtered by kind and
/// restricted to `scope`.
fn collect_units(
    project: &Project,
    kind_filter: Option<UnitKind>,
    scope: Option<&PathScope>,
) -> Vec<Unit> {
    project
        .extract()
        .into_iter()
        .filter(|file| {
            scope.is_none_or(|s| s.matches(&project.root().join(&file.path)))
        })
        .flat_map(|file| file.units)
        .filter(|unit| kind_filter.as_ref().is_none_or(|k| &unit.kind == k))
        .collect()
}

/// Handle the 'ls' command to list symbols
pub fn handle_ls(
    path: &Path,
    kind_filter: Option<String>,
    format: OutputFormat,
    explicit_root: Option<&Path>,
) -> Result<()> {
    let root = find_project_root(path, explicit_root);
    let project = Project::open(&root);
    let kind_filter = kind_filter.map(|k| parse_unit_kind(&k)).transpose()?;

    let cwd = env::current_dir()?;
    let scope = match PathScope::classify(path, &cwd) {
        Some(scope) => scope,
        None => bail!("Path '{}' does not exist", path.display()),
    };

    let all_units = collect_units(&project, kind_filter, Some(&scope));

    match format {
        OutputFormat::Text => print_ls_text(&all_units),
        OutputFormat::Json => print_ls_json(&all_units)?,
    }

    Ok(())
}

fn print_ls_text(all_units: &[Unit]) {
    if all_units.is_empty() {
        println!("No symbols found.");
        return;
    }

    println!(
        "{:<40} {:<10} {:<30} {:>6}-{:<6}",
        "ID", "Kind", "File", "Start", "End"
    );
    println!("{}", "-".repeat(100));
    for unit in all_units {
        let kind_str = format!("{:?}", unit.kind);
        let file_str = unit.file.display().to_string();
        println!(
            "{:<40} {:<10} {:<30} {:>6}-{:<6}",
            truncate(&unit.id, 40),
            kind_str,
            truncate(&file_str, 30),
            unit.span.start_line,
            unit.span.end_line,
        );
    }
    println!();
    println!("Total: {} symbols", all_units.len());
}

fn print_ls_json(all_units: &[Unit]) -> Result<()> {
    let output: Vec<_> = all_units
        .iter()
        .map(|unit| {
            serde_json::json!({
                "id": unit.id,
                "kind": format!("{:?}", unit.kind),
                "file": unit.file,
                "span": {
                    "start_line": unit.span.start_line,
                    "end_line": unit.span.end_line,
                },
            })
        })
        .collect();
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}

/// Find a unit by symbol ID.
fn find_unit(project: &Project, symbol: &str) -> Result<Unit> {
    project
        .extract()
        .into_iter()
        .flat_map(|file| file.units)
        .find(|unit| unit.id == symbol)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Symbol '{symbol}' not found. Run 'mdlr ls' to see available symbols."
            )
        })
}

/// Handle the 'get' command to retrieve a symbol
pub fn handle_get(
    symbol: &str,
    format: OutputFormat,
    explicit_root: Option<&Path>,
) -> Result<()> {
    let root = find_project_root(Path::new("."), explicit_root);
    let project = Project::open(&root);
    let unit = find_unit(&project, symbol)?;

    let source_path = project.root().join(&unit.file);
    let source = fs::read_to_string(&source_path)?;
    let lines: Vec<&str> = source.lines().collect();

    let start_idx = unit.span.start_line.saturating_sub(1);
    let end_idx = unit.span.end_line.min(lines.len());
    let content: String = lines[start_idx..end_idx].join("\n");

    match format {
        OutputFormat::Text => {
            println!("Symbol: {}", unit.id);
            println!("Kind: {:?}", unit.kind);
            println!(
                "File: {}:{}-{}",
                unit.file.display(),
                unit.span.start_line,
                unit.span.end_line
            );
            println!();
            println!("{}", content);
        }
        OutputFormat::Json => {
            let output = serde_json::json!({
                "id": unit.id,
                "kind": format!("{:?}", unit.kind),
                "file": unit.file,
                "span": {
                    "start_line": unit.span.start_line,
                    "end_line": unit.span.end_line,
                },
                "content": content,
            });
            println!("{}", serde_json::to_string_pretty(&output)?);
        }
    }

    Ok(())
}

/// Parse a unit kind string
pub fn parse_unit_kind(s: &str) -> Result<UnitKind> {
    match s.to_lowercase().as_str() {
        "function" | "fn" => Ok(UnitKind::Function),
        "method" => Ok(UnitKind::Method),
        "struct" => Ok(UnitKind::Struct),
        "module" | "mod" => Ok(UnitKind::Module),
        _ => bail!(
            "Unknown unit kind '{}'. Valid kinds: function, method, struct, module",
            s
        ),
    }
}

/// Truncate a string to max_len characters
fn truncate(s: &str, max_len: usize) -> String {
    if s.len() <= max_len {
        s.to_string()
    } else {
        format!("{}...", &s[..max_len - 3])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    /// Write a TypeScript file defining one function, `placeholder`.
    fn seed_unit(root: &Path, rel: &str) {
        let source = root.join(rel);
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, "function placeholder() {}\n").unwrap();
    }

    fn ids(units: &[Unit]) -> Vec<String> {
        let mut ids: Vec<String> =
            units.iter().map(|u| u.id.clone()).collect();
        ids.sort();
        ids
    }

    #[test]
    fn collect_units_scoped_to_directory() {
        let temp = TempDir::new().unwrap();
        seed_unit(temp.path(), "src/a.ts");
        seed_unit(temp.path(), "src/b.ts");
        seed_unit(temp.path(), "lib/c.ts");
        let project = Project::open(temp.path());

        // Reproduces issue #1: without scoping, every unit is returned.
        let all = collect_units(&project, None, None);
        assert_eq!(all.len(), 3);

        let scope =
            PathScope::classify(Path::new("src"), project.root()).unwrap();
        let scoped = collect_units(&project, None, Some(&scope));
        assert_eq!(
            ids(&scoped),
            vec!["src/a.ts::placeholder", "src/b.ts::placeholder"]
        );
    }

    #[test]
    fn collect_units_scoped_to_file() {
        let temp = TempDir::new().unwrap();
        seed_unit(temp.path(), "src/a.ts");
        seed_unit(temp.path(), "src/b.ts");
        let project = Project::open(temp.path());

        let scope = PathScope::classify(Path::new("src/a.ts"), project.root())
            .unwrap();
        let scoped = collect_units(&project, None, Some(&scope));
        assert_eq!(ids(&scoped), vec!["src/a.ts::placeholder"]);
    }
}
