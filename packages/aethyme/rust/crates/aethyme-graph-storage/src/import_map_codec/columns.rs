//! Fixed-width columns and the cumulative ends that slice them.

use super::{Column, bad};
use crate::main_graph::MainGraphError;

impl Column<'_> {
    pub(super) fn len(self) -> usize {
        self.0.len() / 4
    }

    pub(super) fn get(self, index: usize) -> u32 {
        let raw = &self.0[index * 4..index * 4 + 4];
        u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]])
    }
}

/// Cumulative ends that never decrease and finish at `total`.
pub(super) fn check_ends(
    column: Column<'_>,
    total: usize,
    what: &str,
) -> Result<(), MainGraphError> {
    let mut previous = 0_u32;
    for position in 0..column.len() {
        let value = column.get(position);
        if value < previous {
            return Err(bad(format!("import map {what} offsets go backwards")));
        }
        previous = value;
    }
    if previous as usize != total {
        return Err(bad(format!("import map {what} offsets do not add up")));
    }
    Ok(())
}

pub(super) fn range(ends: Column<'_>, position: usize) -> std::ops::Range<usize> {
    let start = if position == 0 {
        0
    } else {
        ends.get(position - 1) as usize
    };
    start..ends.get(position) as usize
}
