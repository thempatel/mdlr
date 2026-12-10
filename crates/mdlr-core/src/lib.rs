pub mod graph;

pub use graph::{
    Edge, EdgeKind, Graph, Span, Unit, UnitKind, build, build_with_progress,
};

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Cached extraction data for a single source file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileCacheEntry {
    pub source_path: PathBuf,
    pub units: Vec<Unit>,
    pub cached_at: u64,
}

/// Build a cache file path by appending `.suffix` to the source file name.
///
/// Appends instead of replacing so files that share a stem but differ in
/// extension (e.g. `test.spec.ts` vs `test.spec.tsx`) don't collide.
pub fn cache_file_path(
    cache_dir: &Path,
    source_rel: &Path,
    suffix: &str,
) -> PathBuf {
    let mut path = cache_dir.join(source_rel);
    let new_name = match path.file_name() {
        Some(name) => format!("{}.{}", name.to_string_lossy(), suffix),
        None => format!(".{}", suffix),
    };
    path.set_file_name(new_name);
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Loading parses every entry in `.mdlr/cache`, stale ones included, so
    /// an entry whose units carry fields this build does not read (older
    /// extractors wrote `params`, `branches`, `max_scope_lines`) must still
    /// parse.
    #[test]
    fn loads_entry_with_fields_this_build_does_not_read() {
        let json = r#"{
            "source_path": "src/a.rs",
            "cached_at": 1,
            "units": [{
                "id": "a::f",
                "kind": "Function",
                "file": "src/a.rs",
                "span": {"start_line": 1, "start_col": 0, "end_line": 9, "end_col": 1},
                "reads": [],
                "writes": [],
                "calls": ["a::g"],
                "tags": [],
                "params": 3,
                "branches": 4,
                "max_scope_lines": 5,
                "cognitive_complexity": 6
            }]
        }"#;
        let entry: FileCacheEntry = serde_json::from_str(json).unwrap();
        assert_eq!(entry.units.len(), 1);
        assert_eq!(entry.units[0].cognitive_complexity, 6);
        assert_eq!(entry.units[0].calls, ["a::g"]);
    }
}
