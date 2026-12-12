//! `duplication_pct`: the share of a unit's lines that are copied from, or
//! copied to, somewhere else in the project.
//!
//! Copies are found on normalized tokens (see [`mdlr_core::Token`]) with a
//! Rabin-Karp rolling hash: every window of `min_tokens` tokens is hashed,
//! windows with equal hashes are compared, and each match is extended as far
//! as the tokens keep matching.
//!
//! A unit is charged only for the part of a copy that falls inside it, and
//! only when that part is at least `min_tokens` tokens long. A copy that
//! spans many small units, such as the same three-line constructor followed
//! by the same methods in two classes, charges none of them: each holds too
//! little of it to be worth extracting on its own.

use crate::complexity::DistributionMetrics;
use mdlr_core::{Token, Unit};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// One file's tokens.
pub struct FileTokens<'a> {
    pub path: &'a Path,
    pub tokens: &'a [Token],
}

/// One side of a copy: a run of tokens in one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Run {
    file: usize,
    /// Index of the first token in the file's tokens.
    start: usize,
    len: usize,
}

/// Rolling hash parameters.
const HASH_BASE: u64 = 31;
const HASH_MOD: u64 = 1_000_000_007;

/// Hash buckets with more windows than this are boilerplate (a sequence that
/// repeats hundreds of times) and are skipped: comparing every pair in them
/// dominates the run time.
const MAX_BUCKET_WINDOWS: usize = 200;

/// `duplication_pct` per unit, for units with any duplicated lines.
/// `units` are the units to report on; copies are looked for across all of
/// `files`.
pub fn compute_duplication(
    files: &[FileTokens],
    units: &[Unit],
    min_tokens: usize,
) -> DistributionMetrics {
    let copies = find_copies(files, min_tokens);
    let percentages = attribute(files, units, &copies, min_tokens);
    DistributionMetrics::from_counts(percentages)
}

/// Every pair of matching token runs at least `min_tokens` long, with runs
/// contained in a longer match left out.
fn find_copies(files: &[FileTokens], min_tokens: usize) -> Vec<(Run, Run)> {
    if min_tokens == 0 {
        return Vec::new();
    }
    let values = token_ids(files);
    let mut by_files: HashMap<(usize, usize), Vec<(Run, Run)>> =
        HashMap::new();
    for bucket in hash_windows(&values, min_tokens).values() {
        if bucket.len() < 2 || bucket.len() > MAX_BUCKET_WINDOWS {
            continue;
        }
        for (i, &a) in bucket.iter().enumerate() {
            for &b in &bucket[i + 1..] {
                if let Some(pair) = match_at(&values, a, b, min_tokens) {
                    insert_unless_contained(
                        by_files.entry((a.0, b.0)).or_default(),
                        pair,
                    );
                }
            }
        }
    }
    by_files.into_values().flatten().collect()
}

/// Each file's tokens as numbers, equal for equal token values.
fn token_ids(files: &[FileTokens]) -> Vec<Vec<u64>> {
    let mut ids: HashMap<&str, u64> = HashMap::new();
    files
        .iter()
        .map(|f| {
            f.tokens
                .iter()
                .map(|t| {
                    let next = ids.len() as u64 + 1;
                    *ids.entry(t.value).or_insert(next)
                })
                .collect()
        })
        .collect()
}

/// The `(file, start)` of every window of `min_tokens` tokens, grouped by
/// the window's rolling hash.
fn hash_windows(
    values: &[Vec<u64>],
    min_tokens: usize,
) -> HashMap<u64, Vec<(usize, usize)>> {
    let mut windows: HashMap<u64, Vec<(usize, usize)>> = HashMap::new();
    let base_power = mod_pow(HASH_BASE, (min_tokens - 1) as u64);
    for (file, vals) in values.iter().enumerate() {
        if vals.len() < min_tokens {
            continue;
        }
        let mut hash = 0;
        for v in &vals[..min_tokens] {
            hash = (hash * HASH_BASE + v) % HASH_MOD;
        }
        windows.entry(hash).or_default().push((file, 0));
        for start in 1..=vals.len() - min_tokens {
            let out = vals[start - 1] * base_power % HASH_MOD;
            hash = (hash + HASH_MOD - out) % HASH_MOD;
            hash =
                (hash * HASH_BASE + vals[start + min_tokens - 1]) % HASH_MOD;
            windows.entry(hash).or_default().push((file, start));
        }
    }
    windows
}

/// The maximal match starting at windows `a` and `b`, or `None` when the
/// windows differ (a hash collision), overlap, or are the tail of a match
/// that starts one token earlier.
fn match_at(
    values: &[Vec<u64>],
    (file_a, start_a): (usize, usize),
    (file_b, start_b): (usize, usize),
    min_tokens: usize,
) -> Option<(Run, Run)> {
    let (va, vb) = (&values[file_a], &values[file_b]);
    if start_a > 0 && start_b > 0 && va[start_a - 1] == vb[start_b - 1] {
        return None;
    }
    // Within one file, a copy must not overlap itself.
    let gap =
        if file_a == file_b { start_a.abs_diff(start_b) } else { usize::MAX };
    if gap < min_tokens
        || va[start_a..start_a + min_tokens]
            != vb[start_b..start_b + min_tokens]
    {
        return None;
    }
    let mut len = min_tokens;
    while len < gap
        && start_a + len < va.len()
        && start_b + len < vb.len()
        && va[start_a + len] == vb[start_b + len]
    {
        len += 1;
    }
    Some((
        Run { file: file_a, start: start_a, len },
        Run { file: file_b, start: start_b, len },
    ))
}

/// Add `pair` to `pairs` (all for one pair of files) unless a pair already
/// there contains it; drop the pairs it contains.
fn insert_unless_contained(pairs: &mut Vec<(Run, Run)>, pair: (Run, Run)) {
    let contains = |outer: &(Run, Run), inner: &(Run, Run)| {
        run_contains(&outer.0, &inner.0) && run_contains(&outer.1, &inner.1)
    };
    if pairs.iter().any(|p| contains(p, &pair)) {
        return;
    }
    pairs.retain(|p| !contains(&pair, p));
    pairs.push(pair);
}

fn run_contains(outer: &Run, inner: &Run) -> bool {
    inner.start >= outer.start
        && inner.start + inner.len <= outer.start + outer.len
}

/// Each unit's duplicated lines as a percentage of its span, for units with
/// any. Each line of a copy belongs to the innermost unit whose span holds
/// it; a unit gets its lines of a copy only when it holds at least
/// `min_tokens` of the copy's tokens.
fn attribute(
    files: &[FileTokens],
    units: &[Unit],
    copies: &[(Run, Run)],
    min_tokens: usize,
) -> HashMap<String, usize> {
    let mut out: HashMap<String, usize> = HashMap::new();
    for (unit, lines) in charged_lines(files, units, copies, min_tokens) {
        let span = &units[unit].span;
        let len = span.end_line - span.start_line + 1;
        let pct = (lines.len() * 100 + len / 2) / len;
        // Ids can repeat (e.g. two Rust crates with the same name); report
        // the worst.
        let entry = out.entry(units[unit].id.clone()).or_default();
        *entry = (*entry).max(pct);
    }
    out.retain(|_, pct| *pct > 0);
    out
}

/// The duplicated lines charged to each unit, by index into `units`.
fn charged_lines(
    files: &[FileTokens],
    units: &[Unit],
    copies: &[(Run, Run)],
    min_tokens: usize,
) -> HashMap<usize, HashSet<u32>> {
    let file_index: HashMap<&Path, usize> =
        files.iter().enumerate().map(|(i, f)| (f.path, i)).collect();
    let mut units_by_file: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, unit) in units.iter().enumerate() {
        if let Some(&file) = file_index.get(unit.file.as_path()) {
            units_by_file.entry(file).or_default().push(i);
        }
    }
    let mut owners: HashMap<usize, Vec<Option<usize>>> = HashMap::new();
    let mut charged: HashMap<usize, HashSet<u32>> = HashMap::new();
    for run in copies.iter().flat_map(|(a, b)| [a, b]) {
        let Some(file_units) = units_by_file.get(&run.file) else {
            continue;
        };
        let owner = owners
            .entry(run.file)
            .or_insert_with(|| innermost_by_line(units, file_units));
        let tokens = &files[run.file].tokens[run.start..run.start + run.len];
        let (first, last) = (tokens[0].line, tokens[tokens.len() - 1].line);
        for (unit, count) in shares(tokens, owner) {
            if count < min_tokens {
                continue;
            }
            // Blank and comment-only lines inside the copy count too.
            let lines = (first..=last)
                .filter(|&l| owner.get(l as usize) == Some(&Some(unit)));
            charged.entry(unit).or_default().extend(lines);
        }
    }
    charged
}

/// How many of `tokens` each unit holds, given each line's innermost unit.
fn shares(tokens: &[Token], owner: &[Option<usize>]) -> HashMap<usize, usize> {
    let mut shares: HashMap<usize, usize> = HashMap::new();
    for token in tokens {
        if let Some(Some(unit)) = owner.get(token.line as usize) {
            *shares.entry(*unit).or_default() += 1;
        }
    }
    shares
}

/// For each line of a file, the index of the smallest unit whose span holds
/// it.
fn innermost_by_line(
    units: &[Unit],
    file_units: &[usize],
) -> Vec<Option<usize>> {
    let last = file_units.iter().map(|&i| units[i].span.end_line).max();
    let mut owner: Vec<Option<usize>> = vec![None; last.unwrap_or(0) + 1];
    let size = |i: usize| units[i].span.end_line - units[i].span.start_line;
    for &i in file_units {
        let span = &units[i].span;
        for slot in &mut owner[span.start_line..=span.end_line] {
            if slot.is_none_or(|j| size(i) < size(j)) {
                *slot = Some(i);
            }
        }
    }
    owner
}

fn mod_pow(mut base: u64, mut exp: u64) -> u64 {
    let mut result = 1;
    while exp > 0 {
        if exp % 2 == 1 {
            result = result * base % HASH_MOD;
        }
        base = base * base % HASH_MOD;
        exp >>= 1;
    }
    result
}
