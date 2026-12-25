//! Recovery driven by the journal.

use super::*;

/// Recover one repository's rotation while revalidating the broker's captured
/// cache-root binding immediately before every recovery mutation. The caller
/// holds the repository-scoped preparation-cache lease for the full operation.
pub(crate) fn recover_with_journal_and_root_guard(
    cache_root: &Path,
    resource_db: &Path,
    repository: &str,
    deadline: Instant,
    validate_root: impl FnMut() -> io::Result<()>,
) -> Result<RecoveryProgress, RecoveryError> {
    let result = recover_with_journal_and_root_guard_inner(
        cache_root,
        resource_db,
        repository,
        deadline,
        validate_root,
    );
    // A debt re-proof refusal is counted here, once, under its condition;
    // the read paths that can construct one never count.
    if let Err(error) = &result
        && let Some(condition) = debt_volume_refusal_condition(&error.source)
    {
        count_debt_volume_refusal(condition);
    }
    result
}

/// Detect an uncommitted witness scratch. Without the external journal row it
/// is deliberately not promoted, because recovery must not mutate a published
/// rotation that the host-state journal cannot rediscover after another crash.
pub(crate) fn has_uncommitted_scratch(cache_root: &Path, repository: &str) -> io::Result<bool> {
    let root = open_cache_root(cache_root)?;
    let name = RotationDebt::scratch_component(repository)?;
    Ok(read_component(root.as_raw_fd(), &name)?.is_some()
        || read_component(
            root.as_raw_fd(),
            &RotationDebt::fresh_stage_intent_scratch_component(repository)?,
        )?
        .is_some()
        || read_component(
            root.as_raw_fd(),
            &RotationDebt::fresh_stage_proof_scratch_component(repository)?,
        )?
        .is_some())
}

/// Inspect the current and retired names with descriptor-relative no-follow
/// opens while the caller holds the per-repository preparation-cache lease.
///
/// This is classification only. A caller must finish any committed debt
/// before creating a store, running a command, or treating a storage-budget
/// refusal as permission to skip recovery. Mutations must revalidate the
/// pinned root and exact component identities immediately before acting.
pub(crate) fn recovery_step(cache_root: &Path, debt: &RotationDebt) -> io::Result<RecoveryStep> {
    debt.validate()?;
    let root = open_cache_root(cache_root)?;
    recovery_step_at(&root, debt)
}
