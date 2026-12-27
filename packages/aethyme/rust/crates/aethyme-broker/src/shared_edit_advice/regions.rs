//! Edited regions and whether they collide.

use super::*;

/// Parse the old-side ranges of a zero-context (`-U0`) unified diff.
///
/// Only well-formed `@@ -start[,count] +… @@` headers count. A decorated or
/// summarized diff yields no regions, and therefore no advice, rather than
/// advice built on text that is not a patch.
pub(crate) fn parse_regions(diff: &str) -> Vec<Region> {
    diff.lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("@@ -")?;
            let (old, rest) = rest.split_once(' ')?;
            if !rest.starts_with('+') || !rest.contains(" @@") {
                return None;
            }
            let (start, count) = match old.split_once(',') {
                Some((start, count)) => (start.parse::<u64>().ok()?, count.parse::<u64>().ok()?),
                None => (old.parse::<u64>().ok()?, 1),
            };
            Some(if count == 0 {
                // A pure insertion after line `start`.
                Region {
                    start: 2 * start + 1,
                    end: 2 * start + 1,
                }
            } else {
                Region {
                    start: 2 * start,
                    end: 2 * (start + count - 1),
                }
            })
        })
        .collect()
}

/// Whether two changed regions would collide when merged.
///
/// Mirrors Git's three-way rule: changes to the same or directly adjacent
/// lines conflict, while changes separated by at least one untouched line of
/// the base merge cleanly. Untouched base lines sit on even coordinates, so
/// the regions are separate exactly when an even coordinate lies strictly
/// between them.
fn regions_collide(a: Region, b: Region) -> bool {
    let (first, second) = if a.start <= b.start { (a, b) } else { (b, a) };
    if second.start <= first.end {
        return true;
    }
    let next_even = if (first.end + 1) % 2 == 0 {
        first.end + 1
    } else {
        first.end + 2
    };
    next_even >= second.start
}

/// Whether any region of one side collides with any region of the other.
pub(crate) fn hunks_collide(a: &[Region], b: &[Region]) -> bool {
    a.iter()
        .any(|left| b.iter().any(|right| regions_collide(*left, *right)))
}
