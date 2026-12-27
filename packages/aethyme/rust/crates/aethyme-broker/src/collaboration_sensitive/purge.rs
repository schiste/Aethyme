//! Purging a quarantined incident.

use super::*;

/// Resume an interrupted purge, or begin the first purge after quarantine.
/// The confirmation is the immutable request digest printed by quarantine.
pub fn purge(
    store: &mut CollaborationStore,
    incident_id: &str,
    confirmation: &str,
) -> Result<PurgeOutcome, SensitiveError> {
    let marker = marker_for_incident(store, incident_id, confirmation)?;
    let state: String = store.read_connection().query_row(
        "SELECT state FROM local_sensitive_incidents WHERE id=?1 AND request_digest=?2",
        rusqlite::params![incident_id, confirmation],
        |row| row.get(0),
    )?;
    if state == "purged" {
        return Ok(PurgeOutcome {
            status: status(store, incident_id)?,
            completed: true,
        });
    }
    let Some(_archive) = crate::collaboration_gc::try_admin_exclusive(store)? else {
        add_residual(
            store,
            incident_id,
            "archive_or_capture_active",
            "",
            "transient",
        )?;
        return Err(SensitiveError::Busy);
    };
    let Some(_response) = try_response_exclusive(store)? else {
        add_residual(
            store,
            incident_id,
            "reader_or_writer_active",
            "",
            "transient",
        )?;
        return Err(SensitiveError::Busy);
    };
    let witness = crate::local_authority::status(store)?;
    if witness.status != crate::local_authority::Status::Frozen
        || witness.epoch.as_str() != marker.authority_epoch
    {
        return Err(SensitiveError::NotFrozen);
    }
    let _frozen = crate::local_authority::frozen_guard(store, &witness.epoch)?;
    if unresolved_work(store)? {
        add_residual(
            store,
            incident_id,
            "local_job_liveness_unknown",
            "",
            "transient",
        )?;
        return Err(SensitiveError::UnknownWork);
    }
    store.connection().execute(
        "UPDATE local_sensitive_residuals SET resolved_ms=?2
         WHERE incident_id=?1 AND permanence='transient' AND resolved_ms IS NULL",
        rusqlite::params![incident_id, now_ms()],
    )?;
    let inventory = prepare_inventory(store, &marker)?;
    let mut completed = true;
    let (groups, malformed_view_paths) = view_groups(&inventory);
    let has_views_root = inventory.iter().any(|item| item.relative_path == "views/");
    let has_view_items = inventory
        .iter()
        .any(|item| item.relative_path.starts_with("views/"));
    let mut groups_complete = true;
    if !malformed_view_paths.is_empty() || (has_view_items && !has_views_root) {
        add_residual(
            store,
            incident_id,
            "analysis_view_inventory_incomplete",
            "views/",
            "unclassified",
        )?;
        groups_complete = false;
    }
    for item in &inventory {
        if item.relative_path == "views/" || item.relative_path.starts_with("views/") {
            continue;
        }
        if is_managed_copy_tree_item(&item.relative_path) && is_directory_item(&item.relative_path)
        {
            continue;
        }
        let item_state: Option<String> = store
            .read_connection()
            .query_row(
                "SELECT state FROM local_sensitive_items WHERE incident_id=?1 AND relative_path=?2",
                rusqlite::params![incident_id, item.relative_path],
                |row| row.get(0),
            )
            .optional()?;
        if item_state.as_deref() == Some("deleted") {
            continue;
        }
        if item_state.as_deref() == Some("residual") {
            completed = false;
            continue;
        }
        if !delete_inventory_item(store, incident_id, item)? {
            completed = false;
        }
    }
    if !delete_managed_copy_directories(store, incident_id, &inventory)? {
        completed = false;
    }
    if groups_complete {
        for group in &groups {
            if !delete_view_group(store, incident_id, group)? {
                completed = false;
                groups_complete = false;
            }
        }
    } else if !groups.is_empty() {
        completed = false;
    }
    let states = view_item_states(store, incident_id, &inventory)?;
    if !delete_views_root(store, incident_id, &inventory, &states, groups_complete)? {
        completed = false;
    }
    let unclassified: bool = store.read_connection().query_row(
        "SELECT EXISTS(SELECT 1 FROM local_sensitive_residuals WHERE incident_id=?1 AND permanence='unclassified')",
        [incident_id],
        |row| row.get(0),
    )?;
    // A view group is deleted only while every inventoried generation pin is
    // held exclusively. Legacy readers without that pin contract and already
    // materialized process copies remain outside this cooperative boundary.
    let undeleted_non_view_files: bool = store.read_connection().query_row(
        "SELECT EXISTS(
             SELECT 1 FROM local_sensitive_items
             WHERE incident_id=?1 AND state<>'deleted'
               AND relative_path<>'views' AND relative_path NOT LIKE 'views/%'
         )",
        [incident_id],
        |row| row.get(0),
    )?;
    let cleanup_receipt: Option<i64> = store.read_connection().query_row(
        "SELECT database_cleanup_completed_ms FROM local_sensitive_incidents WHERE id=?1",
        [incident_id],
        |row| row.get(0),
    )?;
    let legacy_readers_unresolved: bool = store.read_connection().query_row(
        "SELECT EXISTS(SELECT 1 FROM local_sensitive_residuals
         WHERE incident_id=?1 AND code='legacy_binary_readers_and_process_memory'
         AND resolved_ms IS NULL)",
        [incident_id],
        |row| row.get(0),
    )?;
    if !undeleted_non_view_files && !unclassified && cleanup_receipt.is_none() {
        if let Err(error) = clear_managed_database(store, incident_id) {
            add_residual(
                store,
                incident_id,
                "managed_database_cleanup_incomplete",
                "state.db",
                "transient",
            )?;
            store.connection().execute(
                "UPDATE local_sensitive_incidents SET state='quarantined',updated_ms=?2 WHERE id=?1",
                rusqlite::params![incident_id, now_ms()],
            )?;
            return Err(error);
        }
        // Older readers and already-materialized process copies cannot be
        // observed or revoked by this cooperative lock. Keep the permanent
        // quarantine state even after exact managed bytes have been removed.
        store.connection().execute(
            "UPDATE local_sensitive_incidents SET state='quarantined',updated_ms=?2 WHERE id=?1",
            rusqlite::params![incident_id, now_ms()],
        )?;
    } else {
        store.connection().execute(
            "UPDATE local_sensitive_incidents SET state='quarantined',updated_ms=?2 WHERE id=?1",
            rusqlite::params![incident_id, now_ms()],
        )?;
    }
    Ok(PurgeOutcome {
        status: status(store, incident_id)?,
        completed: completed && !unclassified && !legacy_readers_unresolved,
    })
}
