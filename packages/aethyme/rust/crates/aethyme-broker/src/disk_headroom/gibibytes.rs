//! Printing byte counts in GiB.

/// Render bytes for operator-facing messages.
pub(crate) fn format_gibibytes(bytes: u64) -> String {
    gibibytes(bytes)
}

pub(super) fn gibibytes(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}
