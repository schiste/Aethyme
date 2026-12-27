//! Planning and applying a root identity recovery.

use super::*;

/// Read-only plan for upgrading one exact legacy root under the same lock used
/// by admission and removal claims. The caller supplies the host database and
/// repository binding explicitly; environment-selected paths are not consulted.
pub(crate) fn plan_root_identity_recovery(
    host_database: &Path,
    root: &Path,
    repository_root: &Path,
    repository_key: &str,
) -> io::Result<RootIdentityRecoveryPlan> {
    plan_root_identity_recovery_with(
        host_database,
        root,
        repository_root,
        repository_key,
        &directory_identity,
    )
}

pub(super) fn plan_root_identity_recovery_with(
    host_database: &Path,
    root: &Path,
    repository_root: &Path,
    repository_key: &str,
    identity_reader: &impl Fn(&Path, &Metadata) -> io::Result<Option<DirectoryIdentity>>,
) -> io::Result<RootIdentityRecoveryPlan> {
    require_absolute_recovery_paths(host_database, root, repository_root)?;
    let _exclusion = registry_lock(host_database, false)?;
    let connection = open_registry(host_database, false)?;
    let previous_payload = retained_registration(&connection, root)?
        .ok_or_else(|| invalid("no retained root record exists for the exact path"))?;
    Ok(prepare_root_identity_recovery(
        host_database,
        root,
        repository_root,
        repository_key,
        &previous_payload,
        identity_reader,
    )?
    .plan)
}

/// Apply one explicitly reviewed exact-root upgrade. The old payload,
/// replacement payload, and exact owner-marker bytes hashes are all required;
/// the retained row changes only by exact SQL compare-and-swap under the shared
/// registry lock.
pub(crate) fn apply_root_identity_recovery(
    host_database: &Path,
    root: &Path,
    repository_root: &Path,
    repository_key: &str,
    confirm: &str,
) -> io::Result<RootIdentityRecoveryPlan> {
    apply_root_identity_recovery_with(
        host_database,
        root,
        repository_root,
        repository_key,
        confirm,
        &directory_identity,
        || Ok(()),
    )
}

pub(super) fn apply_root_identity_recovery_with(
    host_database: &Path,
    root: &Path,
    repository_root: &Path,
    repository_key: &str,
    confirm: &str,
    identity_reader: &impl Fn(&Path, &Metadata) -> io::Result<Option<DirectoryIdentity>>,
    before_compare_and_swap: impl FnOnce() -> io::Result<()>,
) -> io::Result<RootIdentityRecoveryPlan> {
    apply_root_identity_recovery_with_hooks(
        host_database,
        root,
        repository_root,
        repository_key,
        confirm,
        identity_reader,
        RootIdentityRecoveryHooks {
            before_compare_and_swap,
            after_update_before_reobservation: || Ok(()),
        },
    )
}
