//! Explaining a changed identity and how to recover it.

use super::*;

/// The exact reviewed-recovery command for a retained root whose only
/// fault is a legacy identity saved without a volume UUID. Recovery is bound
/// to the owning repository, so the command names where to run it.
pub(super) fn identity_recovery_command(
    host_database: &Path,
    record: &RootRecord,
) -> Option<String> {
    let saved = record.identity.as_ref()?;
    let current = directory_identity(&record.root, &real_directory(&record.root).ok()?).ok()??;
    (legacy_uuid_recovery_needed(Some(saved), Some(&current)) && saved.inode == current.inode).then(
        || {
            let quote = |path: &Path| crate::broker::shell_quote(&path.to_string_lossy());
            format!(
                "cd {} && aethyme broker gc storage identity plan {} {}",
                quote(&record.repository_root),
                quote(host_database),
                quote(&record.root),
            )
        },
    )
}

pub(super) fn changed_identity_reason(
    object: &str,
    saved: Option<&DirectoryIdentity>,
    current: Option<&DirectoryIdentity>,
) -> String {
    if legacy_uuid_recovery_needed(saved, current)
        && matches!((saved, current), (Some(saved), Some(current)) if saved.inode == current.inode)
    {
        format!(
            "registered {object} has a legacy identity without a saved volume UUID; reviewed identity recovery is required"
        )
    } else {
        format!("registered {object} object or filesystem changed")
    }
}
