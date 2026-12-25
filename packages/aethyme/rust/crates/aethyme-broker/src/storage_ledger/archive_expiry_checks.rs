//! When an archive expires and whether it may be deleted.

use super::*;

/// At most this many archives, or bytes, expire by age in one pass.
pub const AGE_EXPIRY_PER_PASS: usize = 50;

pub const AGE_EXPIRY_BYTES_PER_PASS: u64 = GIB;

/// When an archive's age is up: its manifest creation time plus the larger
/// of `unlanded_archive_days` and its own minimum retention. `None` when
/// expiry is off, the archive is kept, or its manifest has no valid creation
/// time (never removed by age). Removal also needs a served [`Notice`].
pub fn archive_expiry(child: &Child, budgets: &Budgets) -> Option<u64> {
    if budgets.unlanded_archive_days == 0 || child.kept || is_partial_archive_name(&child.name) {
        return None;
    }
    let created = child.created_ms?;
    let age = budgets
        .unlanded_archive_days
        .saturating_mul(24 * 60 * 60 * 1000)
        .max(
            child
                .min_retention_ms
                .unwrap_or(crate::retention::MIN_RECOVERY_ARCHIVE_RETENTION_MS),
        );
    Some(created.saturating_add(age))
}

/// Whether an archive may be removed by age now.
pub fn archive_deletable(
    child: &Child,
    budgets: &Budgets,
    notice: Option<&Notice>,
    now: u64,
) -> bool {
    archive_expiry(child, budgets).is_some_and(|expires| now >= expires)
        && notice.is_some_and(|notice| notice.served(now))
}

/// The earliest plausible manifest time (2017-07-14), and how far ahead of
/// this clock a manifest time may be.
pub(super) const EARLIEST_MANIFEST_MS: u64 = 1_500_000_000_000;

pub(super) const MANIFEST_SKEW_MS: u64 = 24 * 60 * 60 * 1000;
