//! Recovery under a root guard, where unsupported.

use super::*;

pub(crate) fn recover_with_root_guard(
    _cache_root: &Path,
    _repository: &str,
    _deadline: Instant,
    _validate_root: impl FnMut() -> io::Result<()>,
) -> Result<RecoveryProgress, RecoveryError> {
    Err(RecoveryError {
        source: unsupported(),
        progress: RecoveryProgress::default(),
    })
}
