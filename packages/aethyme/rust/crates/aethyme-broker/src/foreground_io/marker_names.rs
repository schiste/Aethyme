//! Marker file names.

use super::*;

pub(super) fn marker_name(device: u64, pid: u32, start: u64, sequence: u64) -> String {
    format!("{device}-{pid}-{start}-{sequence}")
}

/// `(device, process)` from a marker's file name.
pub(super) fn parse_marker_name(name: &str) -> Option<(u64, MarkerProcess)> {
    let mut parts = name.split('-');
    let device = parts.next()?.parse().ok()?;
    let pid = parts.next()?.parse().ok()?;
    let start = parts.next()?.parse().ok()?;
    parts.next()?.parse::<u64>().ok()?;
    parts
        .next()
        .is_none()
        .then_some((device, MarkerProcess { pid, start }))
}
