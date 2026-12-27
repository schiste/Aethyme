//! Reading changed line ranges from a unified diff.

use super::*;

pub(super) fn ranges_key(number: i64) -> String {
    format!("pr_overlap.ranges.{number}")
}

pub(super) fn checked_key(session: i64) -> String {
    format!("pr_overlap.checked.{session}")
}

/// Parse `gh pr list --json number,url,state,headRefName,headRefOid,isDraft,isCrossRepository`.
/// Anything that is not an open PR is dropped; unparseable output is empty.
pub(super) fn parse_open_prs(stdout: &str) -> Vec<OpenPr> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(stdout.trim()) else {
        return Vec::new();
    };
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter(|pr| {
            pr["state"]
                .as_str()
                .is_none_or(|state| state.eq_ignore_ascii_case("open"))
        })
        .filter_map(|pr| {
            Some(OpenPr {
                number: pr["number"].as_i64()?,
                url: pr["url"].as_str().unwrap_or_default().to_string(),
                head: pr["headRefName"].as_str()?.to_string(),
                head_oid: pr["headRefOid"]
                    .as_str()
                    .filter(|oid| !oid.is_empty())
                    .map(str::to_string),
                draft: pr["isDraft"].as_bool(),
                cross_repository: pr["isCrossRepository"].as_bool(),
            })
        })
        .take(MAX_OPEN_PRS)
        .collect()
}

/// Changed old-side line ranges from a unified diff of any context size.
///
/// Returns `None` when the diff is too large to be precise about. A created,
/// deleted, binary or mode-only file change is recorded as the whole file, so
/// two sessions creating the same path read as conflicting (add/add).
pub(crate) fn parse_unified_diff(text: &str) -> Option<FileRanges> {
    if text.len() > MAX_DIFF_BYTES {
        return None;
    }
    let mut ranges = FileRanges::new();
    let mut old_path: Option<String> = None;
    let mut path: Option<String> = None;
    let mut file_has_hunk = false;
    let mut next_old: u32 = 0;
    // Lines of the current hunk still to read on each side. A hunk ends when
    // both reach zero, so a removed line whose text starts with `-- ` is never
    // mistaken for a file header.
    let mut old_left: u32 = 0;
    let mut new_left: u32 = 0;
    // True right after removed lines: an insertion there replaces them rather
    // than adding a change of its own.
    let mut replacing = false;

    fn mark(ranges: &mut FileRanges, path: &Option<String>, span: (u32, u32)) {
        if let Some(path) = path {
            ranges.entry(path.clone()).or_default().push(span);
        }
    }

    for line in text.lines() {
        if old_left > 0 || new_left > 0 {
            match line.as_bytes().first() {
                Some(b' ') => {
                    replacing = false;
                    next_old = next_old.saturating_add(1);
                    old_left = old_left.saturating_sub(1);
                    new_left = new_left.saturating_sub(1);
                }
                Some(b'-') => {
                    mark(&mut ranges, &path, (next_old, next_old));
                    next_old = next_old.saturating_add(1);
                    old_left = old_left.saturating_sub(1);
                    replacing = true;
                }
                // An insertion sits between two old lines.
                Some(b'+') => {
                    if !replacing {
                        mark(&mut ranges, &path, (next_old.saturating_sub(1), next_old));
                    }
                    new_left = new_left.saturating_sub(1);
                }
                _ => {}
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if !file_has_hunk {
                mark(&mut ranges, &path, WHOLE_FILE);
            }
            // `a/<path> b/<path>`; refined by the `+++` header when present.
            path = rest
                .rsplit_once(" b/")
                .map(|(_, new)| new.to_string())
                .or_else(|| rest.strip_prefix("a/").map(str::to_string));
            old_path = None;
            file_has_hunk = false;
        } else if let Some(old) = line.strip_prefix("--- ") {
            old_path = old.strip_prefix("a/").map(str::to_string);
        } else if let Some(new) = line.strip_prefix("+++ ") {
            match new.strip_prefix("b/") {
                Some(new) => path = Some(new.to_string()),
                // Deleted file: the old path is the one both sides share.
                None => path = old_path.clone().or(path.take()),
            }
            // A created or deleted file is a whole-file change even though the
            // diff carries a hunk for its contents: two sessions creating the
            // same path conflict (add/add).
            if old_path.is_none() || new == "/dev/null" {
                mark(&mut ranges, &path, WHOLE_FILE);
            }
        } else if let Some(header) = line.strip_prefix("@@ ") {
            let mut sides = header.split_whitespace();
            let (Some(old), Some(new)) = (
                sides.next().and_then(|side| side.strip_prefix('-')),
                sides.next().and_then(|side| side.strip_prefix('+')),
            ) else {
                continue;
            };
            let count = |side: &str| -> Option<(u32, u32)> {
                Some(match side.split_once(',') {
                    Some((start, count)) => (start.parse().ok()?, count.parse().ok()?),
                    None => (side.parse().ok()?, 1),
                })
            };
            let (start, old_count) = count(old)?;
            let (_, new_count) = count(new)?;
            // `-a,0` means the change sits after line `a`.
            next_old = if old_count == 0 { start + 1 } else { start };
            old_left = old_count;
            new_left = new_count;
            replacing = false;
            file_has_hunk = true;
        }
    }
    if !file_has_hunk {
        mark(&mut ranges, &path, WHOLE_FILE);
    }
    if ranges.len() > MAX_FILES_PER_DIFF {
        return None;
    }
    for spans in ranges.values_mut() {
        spans.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(spans.len());
        for &(start, end) in spans.iter() {
            match merged.last_mut() {
                Some(last) if start <= last.1.saturating_add(1) => last.1 = last.1.max(end),
                _ => merged.push((start, end)),
            }
        }
        merged.dedup();
        *spans = merged;
    }
    Some(ranges)
}
