//! Why a transcript was left alone.

use super::*;

impl Skipped {
    pub(super) fn new(reason: SkipReason, detail: impl Into<String>) -> Self {
        Self {
            reason,
            detail: detail.into(),
        }
    }

    /// An I/O failure on a path beneath a provider root (never content).
    pub(super) fn io(what: &str, path: &Path, error: &io::Error) -> Self {
        Self::new(
            SkipReason::Io,
            format!("{what} {}: {error}", path.display()),
        )
    }
}
