//! Unresolved LFS pointers and materialized files.

use super::*;

pub(super) fn unresolved_lfs(bytes: &[u8]) -> bool {
    // Git LFS trims surrounding Unicode whitespace and accepts legacy version
    // aliases. Refuse recognized pointer headers conservatively, even malformed
    // metadata; this raw profile has no LFS resolver.
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let first = text.trim().lines().next().unwrap_or("");
    matches!(
        first,
        "version https://git-lfs.github.com/spec/v1"
            | "version https://hawser.github.com/spec/v1"
            | "version http://git-media.io/v/2"
    )
}

pub(super) fn verify_materialized(
    path: &Path,
    manifest: &SourceSnapshot,
) -> Result<(), SnapshotError> {
    for entry in manifest.entries() {
        let name = std::str::from_utf8(entry.path()).map_err(|_| SnapshotError::Tampered)?;
        let file = path.join(name);
        let metadata = std::fs::symlink_metadata(&file)?;
        if !metadata.is_file()
            || ObjectDigest::of(&std::fs::read(&file)?).raw() != *entry.content_sha256()
        {
            return Err(SnapshotError::Tampered);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let executable = metadata.permissions().mode() & 0o111 != 0;
            if executable != (entry.kind() == EntryKind::Executable) {
                return Err(SnapshotError::Tampered);
            }
            std::fs::set_permissions(
                &file,
                std::fs::Permissions::from_mode(if executable { 0o555 } else { 0o444 }),
            )?;
        }
    }
    Ok(())
}
