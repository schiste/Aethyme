//! Whether two sets of line ranges conflict, and how they read.

use super::*;

/// Whether any span of `left` lies within [`ADJACENT_LINES`] of one in `right`.
pub(crate) fn spans_conflict(left: &[(u32, u32)], right: &[(u32, u32)]) -> bool {
    left.iter().any(|&(a_start, a_end)| {
        right.iter().any(|&(b_start, b_end)| {
            a_start <= b_end.saturating_add(ADJACENT_LINES)
                && b_start <= a_end.saturating_add(ADJACENT_LINES)
        })
    })
}

/// Compare one session's ranges with one PR's.
fn display_ranges(ranges: &[(u32, u32)]) -> (Vec<PrOverlapLineRange>, bool) {
    if ranges.contains(&WHOLE_FILE) {
        return (vec![PrOverlapLineRange::WholeFile], false);
    }
    let truncated = ranges.len() > MAX_REPORTED_RANGES_PER_SIDE;
    let displayed = ranges
        .iter()
        .take(MAX_REPORTED_RANGES_PER_SIDE)
        .map(|&(start, end)| PrOverlapLineRange::Lines { start, end })
        .collect();
    (displayed, truncated)
}

pub(super) fn compare(
    session: &FileRanges,
    pr: &FileRanges,
    pull_request_basis: PrOverlapRangeBasis,
) -> Option<(Vec<String>, bool, PrOverlapLineDetails)> {
    let mut files = Vec::new();
    let mut conflicting = false;
    let mut line_files = Vec::new();
    let mut truncated = false;
    for (path, spans) in session {
        if let Some(other) = pr.get(path) {
            files.push(path.clone());
            conflicting |= spans_conflict(spans, other);
            if line_files.len() < MAX_REPORTED_RANGE_FILES {
                let (session_ranges, session_truncated) = display_ranges(spans);
                let (pr_ranges, pr_truncated) = display_ranges(other);
                truncated |= session_truncated || pr_truncated;
                line_files.push(PrOverlapPathRanges {
                    path: path.clone(),
                    session_old_side: session_ranges,
                    pull_request_old_side: pr_ranges,
                });
            } else {
                truncated = true;
            }
        }
    }
    (!files.is_empty()).then_some((
        files,
        conflicting,
        PrOverlapLineDetails {
            files: line_files,
            truncated,
            pull_request_basis,
        },
    ))
}

pub(super) fn wait() -> QueueWait {
    QueueWait::Seconds(60)
}
