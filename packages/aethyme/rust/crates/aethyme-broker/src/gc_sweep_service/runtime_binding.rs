//! How a plan binds to the installed runtime.

use super::*;

/// How a recorded service's runtime relates to its installation's current
/// selection. A managed tick only runs the pair `current` selects (its
/// preflight verifies the recorded router as the installer receipt's
/// router), so a present runtime that is no longer current refuses every
/// tick just as a removed one does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RuntimeBinding {
    /// The recorded router is the one `current` selects.
    Current,
    /// The recorded router exists but `current` selects another one.
    Stale,
    /// The recorded router is gone.
    Gone,
    /// The installation's `current` selector cannot be read: proves nothing.
    Unknown,
}

impl RuntimeBinding {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::Stale => "stale",
            Self::Gone => "gone",
            Self::Unknown => "unknown",
        }
    }

    /// Whether a refresh to the current runtime is what this binding needs.
    pub(super) fn needs_refresh(self) -> bool {
        matches!(self, Self::Stale | Self::Gone)
    }
}

/// The router the installation rooted at `managed_root` currently selects,
/// resolved through its `current` selector. A few `lstat`/`readlink` calls:
/// no process, no launchd, no hashing.
pub(super) fn current_selection(managed_root: &Path) -> Option<PathBuf> {
    fs::canonicalize(managed_root.join("current").join("aethyme")).ok()
}

/// Classify `router` against the selection of `managed_root`.
pub(super) fn runtime_binding(router: &Path, managed_root: &Path) -> RuntimeBinding {
    if !router.exists() {
        return RuntimeBinding::Gone;
    }
    let Ok(router) = fs::canonicalize(router) else {
        return RuntimeBinding::Unknown;
    };
    match current_selection(managed_root) {
        Some(current) if current == router => RuntimeBinding::Current,
        Some(_) => RuntimeBinding::Stale,
        None => RuntimeBinding::Unknown,
    }
}
