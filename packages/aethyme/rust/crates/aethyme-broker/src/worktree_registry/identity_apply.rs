//! Applying a root identity recovery: this rewrites records and markers.

use super::*;

pub(super) fn apply_root_identity_recovery_with_hooks<BeforeUpdate, AfterUpdate>(
    host_database: &Path,
    root: &Path,
    repository_root: &Path,
    repository_key: &str,
    confirm: &str,
    identity_reader: &impl Fn(&Path, &Metadata) -> io::Result<Option<DirectoryIdentity>>,
    hooks: RootIdentityRecoveryHooks<BeforeUpdate, AfterUpdate>,
) -> io::Result<RootIdentityRecoveryPlan>
where
    BeforeUpdate: FnOnce() -> io::Result<()>,
    AfterUpdate: FnOnce() -> io::Result<()>,
{
    let RootIdentityRecoveryHooks {
        before_compare_and_swap,
        after_update_before_reobservation,
    } = hooks;
    require_absolute_recovery_paths(host_database, root, repository_root)?;
    let _exclusion = registry_lock(host_database, false)?;
    let mut connection = open_existing_registry_for_write(host_database)?;
    let previous_payload = retained_registration(&connection, root)?
        .ok_or_else(|| invalid("no retained root record exists for the exact path"))?;
    let prepared = prepare_root_identity_recovery(
        host_database,
        root,
        repository_root,
        repository_key,
        &previous_payload,
        identity_reader,
    )?;
    if prepared.plan.confirmation != confirm {
        return Err(invalid(
            "old:new:owner-marker confirmation does not match the current exact-root recovery plan",
        ));
    }

    // This hook is a no-op in production. It makes a writer that ignores the
    // registry lock deterministic in the CAS regression test.
    before_compare_and_swap()?;

    let transaction = connection
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(invalid)?;
    let changed = transaction
        .execute(
            "UPDATE roots SET payload=?1 WHERE key=?2 AND payload=?3",
            params![
                prepared.replacement_payload,
                prepared.key,
                prepared.previous_payload
            ],
        )
        .map_err(invalid)?;
    if changed != 1 {
        return Err(invalid(
            "retained root history changed before exact recovery update; current row was preserved",
        ));
    }

    // This test-only hook models an external marker writer after the row has
    // been updated but before the transaction's final live reobservation.
    after_update_before_reobservation()?;

    let observed = observe_recovery_record(
        &prepared.replacement_record,
        root,
        repository_root,
        repository_key,
        identity_reader,
    )?;
    if observed.owner_marker_payload != prepared.owner_marker_payload {
        return Err(invalid(
            "owner marker bytes changed during recovery; transaction rolled back",
        ));
    }
    let current_payload = serde_json::to_string(&observed.record).map_err(invalid)?;
    if current_payload != prepared.replacement_payload {
        return Err(invalid(
            "root, origin, or owner marker changed during recovery; transaction rolled back",
        ));
    }
    transaction.commit().map_err(invalid)?;
    let mut plan = prepared.plan;
    plan.applied = true;
    Ok(plan)
}
