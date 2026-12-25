//! Quarantining store files and restoring them.

use super::*;

pub(super) fn quarantine(repo: &Path, kind: Kind) -> PathBuf {
    store(repo).join(QUARANTINE).join(kind.directory())
}

/// Move a quarantined file back; when JJ has written the same
/// (content-addressed) file again meanwhile, drop the quarantined copy.
pub(super) fn restore_one(repo: &Path, kind: Kind, id: &str) -> std::io::Result<()> {
    let held = quarantine(repo, kind).join(id);
    let home = store(repo).join(kind.directory()).join(id);
    if std::fs::symlink_metadata(&home).is_ok() {
        return std::fs::remove_file(&held);
    }
    std::fs::rename(&held, &home)
}

/// Move back everything a crashed pass left in the quarantine.
pub(super) fn restore_quarantine(repo: &Path) -> Result<u64, WalkError> {
    let mut restored = 0;
    for kind in [Kind::View, Kind::Operation] {
        let entries = match std::fs::read_dir(quarantine(repo, kind)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(WalkError::QuarantineUnreadable),
        };
        for entry in entries {
            let name = entry
                .map_err(|_| WalkError::QuarantineUnreadable)?
                .file_name();
            let Some(id) = name.to_str().filter(|name| is_id(name)) else {
                continue;
            };
            restore_one(repo, kind, id).map_err(|_| WalkError::QuarantineUnreadable)?;
            restored += 1;
        }
    }
    Ok(restored)
}
