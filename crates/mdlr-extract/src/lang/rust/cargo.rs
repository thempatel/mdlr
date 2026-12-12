//! Cargo packages and their build targets, read from `Cargo.toml` files.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// A build target: one crate with its root file.
#[derive(Debug, Clone)]
pub(super) struct Target {
    /// The crate name ids start with: the target name with `-` as `_`, or
    /// `build_script_build` for a build script.
    pub name: String,
    /// Root file, relative to the project root.
    pub root: PathBuf,
    /// Whether this is the package's library (other crates can `use` it).
    pub is_lib: bool,
    /// The package's name.
    pub package: String,
    /// Dependencies used under another name: (name in code, package name),
    /// from `dep = { package = "..." }`.
    pub renamed_deps: Vec<(String, String)>,
}

/// The targets of every workspace member. With a workspace manifest at the
/// root, its members (and the root package, if any) are the packages;
/// otherwise every `Cargo.toml` with a `[package]` is.
pub(super) fn targets(root: &Path, files: &HashSet<PathBuf>) -> Vec<Target> {
    let manifests: Vec<&PathBuf> = files
        .iter()
        .filter(|f| f.file_name() == Some("Cargo.toml".as_ref()))
        .collect();
    let read = |rel: &Path| -> Option<toml::Table> {
        std::fs::read_to_string(root.join(rel)).ok()?.parse().ok()
    };

    let mut package_dirs: Vec<PathBuf> = Vec::new();
    match read(Path::new("Cargo.toml")) {
        Some(root_manifest) => {
            if root_manifest.contains_key("package") {
                package_dirs.push(PathBuf::new());
            }
            if let Some(ws) =
                root_manifest.get("workspace").and_then(|w| w.as_table())
            {
                let patterns = |key: &str| -> Vec<String> {
                    ws.get(key)
                        .and_then(|v| v.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|v| v.as_str())
                                .map(String::from)
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let members = patterns("members");
                let exclude = patterns("exclude");
                for manifest in &manifests {
                    let dir = manifest.parent().unwrap_or(Path::new(""));
                    if dir.as_os_str().is_empty() {
                        continue;
                    }
                    let matches = |p: &String| glob_match(p, dir);
                    if members.iter().any(matches)
                        && !exclude.iter().any(matches)
                    {
                        package_dirs.push(dir.to_path_buf());
                    }
                }
            }
        }
        None => {
            for manifest in &manifests {
                package_dirs.push(
                    manifest.parent().unwrap_or(Path::new("")).to_path_buf(),
                );
            }
        }
    }
    package_dirs.sort();
    package_dirs.dedup();

    let mut out = Vec::new();
    for dir in package_dirs {
        let Some(manifest) = read(&dir.join("Cargo.toml")) else {
            continue;
        };
        if let Some(package) =
            manifest.get("package").and_then(|p| p.as_table())
        {
            package_targets(&dir, package, &manifest, files, &mut out);
        }
    }
    out
}

/// The dependencies a manifest renames with `package = "..."`.
fn renamed_deps(manifest: &toml::Table) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for key in ["dependencies", "dev-dependencies", "build-dependencies"] {
        let Some(deps) = manifest.get(key).and_then(|d| d.as_table()) else {
            continue;
        };
        for (name, spec) in deps {
            if let Some(package) = spec.get("package").and_then(|p| p.as_str())
            {
                out.push((name.replace('-', "_"), package.to_string()));
            }
        }
    }
    out
}

fn package_targets(
    dir: &Path,
    package: &toml::Table,
    manifest: &toml::Table,
    files: &HashSet<PathBuf>,
    out: &mut Vec<Target>,
) {
    let Some(package_name) = package.get("name").and_then(|n| n.as_str())
    else {
        return;
    };
    let exists = |rel: &Path| files.contains(&dir.join(rel));
    let renamed_deps = renamed_deps(manifest);
    let mut push = |name: &str, rel: &Path, is_lib: bool| {
        if exists(rel) {
            out.push(Target {
                name: name.replace('-', "_"),
                root: normalize(&dir.join(rel)),
                is_lib,
                package: package_name.to_string(),
                renamed_deps: renamed_deps.clone(),
            });
        }
    };

    // Library.
    let lib = manifest.get("lib").and_then(|l| l.as_table());
    let lib_name = lib
        .and_then(|l| l.get("name"))
        .and_then(|n| n.as_str())
        .unwrap_or(package_name);
    let lib_path = lib
        .and_then(|l| l.get("path"))
        .and_then(|p| p.as_str())
        .unwrap_or("src/lib.rs");
    push(lib_name, Path::new(lib_path), true);

    // Build script.
    match package.get("build") {
        Some(toml::Value::String(path)) => {
            push("build_script_build", Path::new(path), false)
        }
        Some(toml::Value::Boolean(false)) => {}
        _ => push("build_script_build", Path::new("build.rs"), false),
    }

    let auto =
        |key: &str| package.get(key).and_then(|v| v.as_bool()).unwrap_or(true);
    let kinds: [(&str, &str, &str); 4] = [
        ("bin", "src/bin", "autobins"),
        ("example", "examples", "autoexamples"),
        ("test", "tests", "autotests"),
        ("bench", "benches", "autobenches"),
    ];
    for (kind, auto_dir, auto_key) in kinds {
        let mut seen: Vec<(String, PathBuf)> = Vec::new();
        for entry in
            manifest.get(kind).and_then(|v| v.as_array()).into_iter().flatten()
        {
            let Some(table) = entry.as_table() else {
                continue;
            };
            let name = table.get("name").and_then(|n| n.as_str());
            let path =
                table.get("path").and_then(|p| p.as_str()).map(PathBuf::from);
            let (name, path) = match (name, path) {
                (Some(name), Some(path)) => (name.to_string(), path),
                (Some(name), None) => {
                    let path = if kind == "bin" && name == package_name {
                        PathBuf::from("src/main.rs")
                    } else {
                        let file =
                            Path::new(auto_dir).join(format!("{name}.rs"));
                        if exists(&file) {
                            file
                        } else {
                            Path::new(auto_dir).join(name).join("main.rs")
                        }
                    };
                    (name.to_string(), path)
                }
                (None, Some(path)) => {
                    let stem = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string();
                    (stem, path)
                }
                (None, None) => continue,
            };
            seen.push((name, path));
        }
        if auto(auto_key) {
            let mut discovered = Vec::new();
            if kind == "bin" && exists(Path::new("src/main.rs")) {
                discovered.push((
                    package_name.to_string(),
                    PathBuf::from("src/main.rs"),
                ));
            }
            discovered.extend(discover(dir, Path::new(auto_dir), files));
            for (name, path) in discovered {
                if !seen.iter().any(|(n, p)| *n == name || *p == path) {
                    seen.push((name, path));
                }
            }
        }
        for (name, path) in seen {
            push(&name, &path, false);
        }
    }
}

/// `<dir>/*.rs` and `<dir>/*/main.rs` under the package, as (name, path).
fn discover(
    package_dir: &Path,
    sub: &Path,
    files: &HashSet<PathBuf>,
) -> Vec<(String, PathBuf)> {
    let base = package_dir.join(sub);
    let mut out: Vec<(String, PathBuf)> = files
        .iter()
        .filter_map(|f| {
            let rest = f.strip_prefix(&base).ok()?;
            let parts: Vec<&str> =
                rest.iter().filter_map(|p| p.to_str()).collect();
            match parts.as_slice() {
                [file] if file.ends_with(".rs") => Some((
                    file.trim_end_matches(".rs").to_string(),
                    sub.join(file),
                )),
                [dir, "main.rs"] => {
                    Some((dir.to_string(), sub.join(dir).join("main.rs")))
                }
                _ => None,
            }
        })
        .collect();
    out.sort();
    out
}

/// Resolve `.` and `..` components without touching the file system.
pub(super) fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Whether `dir` matches a workspace member pattern like `crates/*`.
fn glob_match(pattern: &str, dir: &Path) -> bool {
    let pattern: Vec<&str> = pattern
        .trim_end_matches('/')
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    let parts: Vec<&str> = dir.iter().filter_map(|p| p.to_str()).collect();
    pattern.len() == parts.len()
        && pattern
            .iter()
            .zip(&parts)
            .all(|(p, s)| wildcard(p.as_bytes(), s.as_bytes()))
}

fn wildcard(p: &[u8], s: &[u8]) -> bool {
    match (p.first(), s.first()) {
        (None, None) => true,
        (Some(b'*'), _) => {
            wildcard(&p[1..], s) || (!s.is_empty() && wildcard(p, &s[1..]))
        }
        (Some(b'?'), Some(_)) => wildcard(&p[1..], &s[1..]),
        (Some(a), Some(b)) if a == b => wildcard(&p[1..], &s[1..]),
        _ => false,
    }
}
