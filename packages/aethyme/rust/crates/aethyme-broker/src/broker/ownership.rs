//! Ownership audits, guarded execution and path identities.

use super::*;

#[derive(Debug, Clone, serde::Serialize)]
pub struct OwnershipAuditReport {
    pub session_id: i64,
    pub base_commit: String,
    pub head_commit: String,
    pub changed_paths: Vec<String>,
    pub missing_lease_paths: Vec<String>,
    /// Always empty: another session's lease never fails the audit. Kept so
    /// the JSON shape stays stable; overlaps are in `warned_leases`.
    pub conflicting_leases: Vec<LeaseBlocker>,
    /// Other sessions' leases on changed paths. They never block; each
    /// carries the reason it is reported, and on submit the severity of the
    /// overlap (whether the two sessions' edits conflict).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warned_leases: Vec<LeaseBlocker>,
    pub foreign_paths: Vec<String>,
    pub ok: bool,
}

impl OwnershipAuditReport {
    pub fn failure_summary(&self) -> String {
        let mut parts = Vec::new();
        if !self.missing_lease_paths.is_empty() {
            parts.push(format!(
                "{} path(s) without a session lease",
                self.missing_lease_paths.len()
            ));
        }
        if !self.foreign_paths.is_empty() {
            parts.push(format!(
                "{} adoption-time foreign path(s)",
                self.foreign_paths.len()
            ));
        }
        if parts.is_empty() {
            format!("ownership audit failed for session {}", self.session_id)
        } else {
            format!(
                "ownership audit failed for session {}: {}",
                self.session_id,
                parts.join(", ")
            )
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct GuardedExecReport {
    pub session_id: i64,
    pub command: Vec<String>,
    pub exit_code: Option<i32>,
    pub command_success: bool,
    /// Elapsed wall time in milliseconds for the guarded execution phases.
    pub phase_timings_ms: std::collections::BTreeMap<String, u64>,
    /// Always serialized. True only when supervised execution had no completed
    /// result before its deadline and process-group cleanup was verified;
    /// normal child exits and legacy execution report false.
    pub command_timed_out: bool,
    /// The post-execution ownership audit, independent of the child exit status.
    pub ownership_ok: bool,
    /// Always empty; see [`OwnershipAuditReport::conflicting_leases`].
    pub conflicting_leases: Vec<LeaseBlocker>,
    /// Other sessions' leases on touched paths. They never refuse them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warned_leases: Vec<LeaseBlocker>,
    pub before_dirty_paths: Vec<String>,
    pub after_dirty_paths: Vec<String>,
    pub newly_dirty_paths: Vec<String>,
    pub new_untracked_paths: Vec<String>,
    pub modified_preexisting_dirty_paths: Vec<String>,
    pub touched_paths: Vec<String>,
    pub outside_lease_paths: Vec<String>,
    pub foreign_paths: Vec<String>,
    pub ok: bool,
}

pub(super) fn snapshot_path_identities(
    root: &Path,
    paths: &[String],
) -> Result<std::collections::BTreeMap<String, String>, BrokerOpError> {
    paths
        .iter()
        .map(|path| Ok((path.clone(), working_path_identity(root, path)?)))
        .collect()
}

/// Hash one working-tree path without retaining its contents. Missing paths,
/// symlink targets, file modes, and regular file bytes have distinct identities.
pub(super) fn working_path_identity(root: &Path, relative: &str) -> Result<String, BrokerOpError> {
    let path = root.join(relative);
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok("missing".into());
        }
        Err(source) => {
            return Err(BrokerError::Io {
                path: path.clone(),
                source,
            }
            .into());
        }
    };
    let mut digest = Sha256::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        digest.update(metadata.permissions().mode().to_le_bytes());
    }
    if metadata.file_type().is_symlink() {
        digest.update(b"symlink\0");
        let target = std::fs::read_link(&path).map_err(|source| BrokerError::Io {
            path: path.clone(),
            source,
        })?;
        digest.update(target.to_string_lossy().as_bytes());
    } else if metadata.is_file() {
        digest.update(b"file\0");
        let mut file = File::open(&path).map_err(|source| BrokerError::Io {
            path: path.clone(),
            source,
        })?;
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let read = file.read(&mut buffer).map_err(|source| BrokerError::Io {
                path: path.clone(),
                source,
            })?;
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
        }
    } else {
        digest.update(b"other\0");
        digest.update(metadata.len().to_le_bytes());
        if let Ok(modified) = metadata.modified()
            && let Ok(duration) = modified.duration_since(std::time::UNIX_EPOCH)
        {
            digest.update(duration.as_nanos().to_le_bytes());
        }
    }
    Ok(format!("{:x}", digest.finalize()))
}
