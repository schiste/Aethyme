//! Resolving, inspecting and unlinking gate logs.

use super::*;

impl GateDir {
    /// `None` unless `.aethyme/logs/gates` resolves, through every ancestor,
    /// to a directory inside the repository root: a link anywhere on the way
    /// would let an unlink leave it.
    pub(crate) fn resolve(main_root: &Path) -> Option<GateDir> {
        let _span = crate::phase_telemetry::span("gate_log_retention_resolve");
        let resolved = match (
            std::fs::canonicalize(main_root.join(GATE_LOG_DIR)),
            std::fs::canonicalize(main_root),
        ) {
            (Ok(resolved), Ok(root)) if resolved == root.join(GATE_LOG_DIR) => resolved,
            _ => return None,
        };
        let captured = identity(&resolved)?;
        Some(GateDir { resolved, captured })
    }

    /// Still the directory the pass resolved: a swap since then (a link put
    /// in place of an ancestor, the directory replaced) is not.
    pub(crate) fn unchanged(&self) -> bool {
        identity(&self.resolved) == Some(self.captured)
    }

    /// Judge the log `path` a row names, without following a link.
    pub(crate) fn inspect(&self, path: &Path) -> LogState {
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return LogState::Missing,
            Err(_) => return LogState::Unsafe("cannot inspect"),
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return LogState::Unsafe("not a regular file");
        }
        let inside = path
            .parent()
            .and_then(|parent| std::fs::canonicalize(parent).ok())
            .is_some_and(|parent| parent == self.resolved);
        if !inside {
            return LogState::Unsafe("outside the gate log directory");
        }
        LogState::Safe(metadata.len())
    }

    /// Unlink the regular file `name` directly inside the directory. The
    /// caller has asked the pacer; the directory is re-checked first.
    pub(crate) fn unlink(&self, name: &std::ffi::OsStr) -> Result<(), std::io::Error> {
        if !self.unchanged() {
            return Err(std::io::Error::other("gate log directory changed"));
        }
        std::fs::remove_file(self.resolved.join(name))
    }
}
