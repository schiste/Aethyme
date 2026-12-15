//! Where a base-revision symbol's lines sit at the head revision, from the
//! hunk headers of the same `git diff base head` patch the symbols were
//! mapped from. Pure string work.
//!
//! The head range only frames the head digest; a slightly wrong range gives
//! a digest no ledger row has, which means "prove again", never "fresh".

use std::collections::BTreeMap;

/// One hunk header: `@@ -old_start,old_count +new_start,new_count @@`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
}

fn counts(text: &str) -> Option<(u32, u32)> {
    match text.split_once(',') {
        Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
        None => Some((text.parse().ok()?, 1)),
    }
}

/// Hunks per head-side path. Deleted files (`+++ /dev/null`) are absent.
/// Hunk bodies are skipped by their line counts, so a body line that looks
/// like a header is never read as one.
pub fn hunks_by_head_path(patch: &str) -> BTreeMap<String, Vec<Hunk>> {
    let mut out: BTreeMap<String, Vec<Hunk>> = BTreeMap::new();
    let mut path: Option<String> = None;
    let (mut old_left, mut new_left) = (0u32, 0u32);
    for line in patch.lines() {
        if old_left > 0 || new_left > 0 {
            match line.as_bytes().first() {
                Some(b' ') => {
                    old_left = old_left.saturating_sub(1);
                    new_left = new_left.saturating_sub(1);
                }
                Some(b'-') => old_left = old_left.saturating_sub(1),
                Some(b'+') => new_left = new_left.saturating_sub(1),
                _ => {}
            }
            continue;
        }
        if line.starts_with("diff --git ") {
            path = None;
        } else if let Some(raw) = line.strip_prefix("+++ ") {
            let raw = raw.split('\t').next().unwrap_or(raw).trim();
            path = (raw != "/dev/null").then(|| raw.strip_prefix("b/").unwrap_or(raw).to_string());
        } else if let Some(body) = line.strip_prefix("@@ -") {
            let Some((old, rest)) = body.split_once(" +") else {
                continue;
            };
            let new = rest.split(' ').next().unwrap_or(rest);
            let (Some((old_start, old_count)), Some((new_start, new_count))) =
                (counts(old), counts(new))
            else {
                continue;
            };
            (old_left, new_left) = (old_count, new_count);
            if let Some(path) = &path {
                out.entry(path.clone()).or_default().push(Hunk {
                    old_start,
                    old_count,
                    new_start,
                    new_count,
                });
            }
        }
    }
    out
}

fn map_line(hunks: &[Hunk], line: u32, is_end: bool) -> i64 {
    let mut delta: i64 = 0;
    for hunk in hunks {
        if hunk.old_count == 0 {
            // A pure insertion after `old_start`.
            if line <= hunk.old_start {
                break;
            }
            delta += i64::from(hunk.new_count);
            continue;
        }
        let old_end = hunk.old_start + hunk.old_count - 1;
        if line < hunk.old_start {
            break;
        }
        if line <= old_end {
            let start = i64::from(hunk.new_start);
            return match (is_end, hunk.new_count) {
                (false, 0) => start + 1,
                (false, _) => start,
                (true, 0) => start,
                (true, count) => start + i64::from(count) - 1,
            };
        }
        delta += i64::from(hunk.new_count) - i64::from(hunk.old_count);
    }
    i64::from(line) + delta
}

/// Head-side lines of base lines `start..=end`; `None` when nothing of the
/// range survives at head.
pub fn head_range(hunks: &[Hunk], start: u32, end: u32) -> Option<(u32, u32)> {
    let head_start = map_line(hunks, start, false);
    let head_end = map_line(hunks, end, true);
    (head_start >= 1 && head_end >= head_start).then_some((head_start as u32, head_end as u32))
}
