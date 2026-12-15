//! Map changed line ranges onto the graph units of one file.
//!
//! Rule: a unit is touched by a range when their inclusive line spans
//! overlap. Every overlapping unit is reported, containers (class, impl,
//! module) included: a container's content digest covers its whole text, so
//! any change inside it, even inside a nested method, changes that digest.
//! Over-reporting is safe for a freshness check; under-reporting is not.

use aethyme_graph_storage::GraphUnit;

use super::patch::LineRange;

/// Units touched by the ranges of one file, and how many ranges (hunks)
/// overlapped no unit at all.
pub(super) struct Touched<'a> {
    pub units: Vec<&'a GraphUnit>,
    pub unmapped_hunks: usize,
}

fn overlaps(unit: &GraphUnit, range: LineRange) -> bool {
    unit.start.line <= range.end && range.start <= unit.end.line
}

/// Units of one file touched by any of `ranges`, in input order, unique.
pub(super) fn units_touching<'a>(
    file_units: &[&'a GraphUnit],
    ranges: &[LineRange],
) -> Touched<'a> {
    let mut touched = Touched {
        units: Vec::new(),
        unmapped_hunks: 0,
    };
    for range in ranges {
        let mut hit = false;
        for unit in file_units
            .iter()
            .copied()
            .filter(|unit| overlaps(unit, *range))
        {
            hit = true;
            if !touched.units.iter().any(|seen| std::ptr::eq(*seen, unit)) {
                touched.units.push(unit);
            }
        }
        if !hit && !file_units.is_empty() {
            touched.unmapped_hunks += 1;
        }
    }
    touched
}
