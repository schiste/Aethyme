//! Map changed line ranges onto the graph units of one file.
//!
//! Rule: a unit is touched by a range when their inclusive line spans
//! overlap. When a container (class, impl, module) and units nested inside
//! it both overlap the range, the container is reported only if some line of
//! the range inside the container is not covered by those nested units, so a
//! change to a method reports the method, and a change to a field or to the
//! gap between methods reports the container.

use aethyme_graph_storage::GraphUnit;

use super::patch::LineRange;

fn span(unit: &GraphUnit) -> (u32, u32) {
    (unit.start.line, unit.end.line)
}

fn overlaps(unit: &GraphUnit, range: LineRange) -> bool {
    let (start, end) = span(unit);
    start <= range.end && range.start <= end
}

fn strictly_inside(inner: &GraphUnit, outer: &GraphUnit) -> bool {
    let (inner_span, outer_span) = (span(inner), span(outer));
    inner_span != outer_span && outer_span.0 <= inner_span.0 && inner_span.1 <= outer_span.1
}

/// True when every line of `[start, end]` lies inside one of `covers`.
fn fully_covered(start: u32, end: u32, mut covers: Vec<(u32, u32)>) -> bool {
    covers.sort();
    let mut next = start;
    for (cover_start, cover_end) in covers {
        if cover_start > next {
            return false;
        }
        next = next.max(cover_end.saturating_add(1));
        if next > end {
            return true;
        }
    }
    next > end
}

/// Units of one file touched by any of `ranges`, in input order, unique.
pub(super) fn units_touching<'a>(
    file_units: &[&'a GraphUnit],
    ranges: &[LineRange],
) -> Vec<&'a GraphUnit> {
    let mut touched: Vec<&GraphUnit> = Vec::new();
    for range in ranges {
        let hit: Vec<&GraphUnit> = file_units
            .iter()
            .copied()
            .filter(|unit| overlaps(unit, *range))
            .collect();
        for unit in &hit {
            let inner: Vec<(u32, u32)> = hit
                .iter()
                .filter(|other| strictly_inside(other, unit))
                .map(|other| span(other))
                .collect();
            let (start, end) = span(unit);
            let clipped = (start.max(range.start), end.min(range.end));
            if (inner.is_empty() || !fully_covered(clipped.0, clipped.1, inner))
                && !touched.iter().any(|seen| std::ptr::eq(*seen, *unit))
            {
                touched.push(unit);
            }
        }
    }
    touched
}
