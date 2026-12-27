//! Headroom and size limits of archives.

use super::*;

/// The verified root among `roots` that `dir` lies directly under.
pub(super) fn archive_root_among(
    dir: &Path,
    roots: &[Result<PathBuf, String>],
) -> Result<PathBuf, String> {
    if roots.is_empty() {
        return Err("no recovery archive root".into());
    }
    let mut reasons = Vec::new();
    for root in roots {
        match root {
            Ok(root) => {
                if dir.parent().is_some_and(|parent| same_path(parent, root)) {
                    return Ok(root.clone());
                }
                reasons.push(format!("not directly under {}", root.display()));
            }
            Err(reason) => reasons.push(reason.clone()),
        }
    }
    Err(reasons.join("; "))
}

pub(super) fn same_path(left: &Path, right: &Path) -> bool {
    let canonical =
        |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    canonical(left) == canonical(right)
}

pub(super) const MAX_RECOVERY_ARCHIVE_TREE_ENTRIES: usize = 250_000;

pub(super) const MAX_RECOVERY_ARCHIVE_TREE_DEPTH: usize = 128;

pub(super) const MAX_RECOVERY_MANIFEST_BYTES: u64 = 32 * 1024 * 1024;

/// Check the known archive payload plus the configured reserve requirement
/// against the destination volume. When needed, the bundle's enforced maximum
/// is included; filesystem allocation overhead and concurrent writes are not,
/// so this known-minimum admission check does not guarantee the reserve remains.
pub(super) fn require_recovery_archive_headroom(
    available_bytes: Option<u64>,
    known_payload_bytes: u64,
) -> Result<(), String> {
    let required = known_payload_bytes
        .checked_add(crate::DEFAULT_GATE_HEADROOM_BYTES)
        .ok_or_else(|| "known archive size plus the storage reserve overflows u64".to_owned())?;
    let available_bytes = available_bytes.ok_or_else(|| {
        "cannot measure free space on the archive destination volume; the worktree was left in place"
            .to_owned()
    })?;
    if available_bytes < required {
        return Err(format!(
            "archive destination has {available_bytes} free bytes, below the {required} bytes required for the known payload plus the {}-byte reserve. The bundle maximum is included when needed; filesystem allocation overhead and concurrent writes are not, so this known-minimum check does not guarantee the reserve will remain available; the worktree was left in place",
            crate::DEFAULT_GATE_HEADROOM_BYTES
        ));
    }
    Ok(())
}

pub(super) fn add_archive_size(total: &mut u64, bytes: u64, label: &str) -> Result<(), String> {
    *total = total.checked_add(bytes).ok_or_else(|| {
        format!("known recovery archive size overflows u64 while counting {label}")
    })?;
    Ok(())
}
