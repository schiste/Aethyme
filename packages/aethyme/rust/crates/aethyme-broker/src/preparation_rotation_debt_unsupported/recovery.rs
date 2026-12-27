//! Debt inventory and recovery, where unsupported.

use super::*;

pub(crate) fn inventory(
    _cache_root: &Path,
    _max_entries: usize,
    _deadline: Instant,
) -> io::Result<DebtInventory> {
    Err(unsupported())
}

pub(crate) fn probe(_cache_root: &Path, _max_entries: usize, _deadline: Instant) -> DebtProbe {
    DebtProbe::Unknown
}

pub(crate) fn cache_root_absent_under_observed_parent(
    _cache_root: &Path,
    _deadline: Instant,
) -> io::Result<bool> {
    Err(unsupported())
}

pub(crate) fn recover(
    _cache_root: &Path,
    _repository: &str,
    _deadline: Instant,
) -> Result<RecoveryProgress, RecoveryError> {
    Err(RecoveryError {
        source: unsupported(),
        progress: RecoveryProgress::default(),
    })
}
