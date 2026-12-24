//! Leases, pins and retention release.

use super::*;

/// Keep `target` until `until_ms`, or until released. Refused when the target
/// is not retained now: a lease never resurrects reclaimed source. Taken
/// while holding the archive, so no reclamation interleaves.
pub fn acquire_lease(
    store: &mut CollaborationStore,
    target: &LeaseTarget,
    holder: &str,
    until_ms: i64,
) -> Result<i64, GcError> {
    check_holder(holder)?;
    let _use = archive_use(store).map_err(|source| io(&lock_path(store), source))?;
    let (kind, id, retained) = match target {
        LeaseTarget::Snapshot(id) => (
            "snapshot",
            id.as_str().to_string(),
            snapshot_is_retained(store, id.as_str())?,
        ),
        LeaseTarget::Contribution(lineage) => {
            let retained = store
                .read_connection()
                .query_row(
                    "SELECT base_snapshot, result_snapshot FROM retained_contributions
                     WHERE lineage_record_id = ?1 AND lineage_record_id NOT IN
                         (SELECT lineage_record_id FROM reclaimed_contributions)",
                    [lineage],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                )
                .optional()?;
            let retained = match retained {
                Some((base, result)) => {
                    snapshot_is_retained(store, &base)? && snapshot_is_retained(store, &result)?
                }
                None => false,
            };
            ("contribution", lineage.clone(), retained)
        }
    };
    if !retained {
        return Err(GcError::NotRetained { what: id });
    }
    store.connection().execute(
        "INSERT INTO reader_leases (target_kind, target, holder, until_ms, created_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![kind, id, holder, until_ms, now_ms()],
    )?;
    Ok(store.connection().last_insert_rowid())
}

pub fn release_lease(store: &mut CollaborationStore, lease_id: i64) -> Result<bool, GcError> {
    Ok(store.connection().execute(
        "UPDATE reader_leases SET released_ms = ?2 WHERE lease_id = ?1 AND released_ms IS NULL",
        rusqlite::params![lease_id, now_ms()],
    )? == 1)
}

/// Keep one archive object for an analysis view or as cited evidence.
pub fn pin_object(
    store: &mut CollaborationStore,
    class: PinClass,
    digest: &ObjectDigest,
    holder: &str,
    until_ms: Option<i64>,
) -> Result<i64, GcError> {
    check_holder(holder)?;
    let _use = archive_use(store).map_err(|source| io(&lock_path(store), source))?;
    if !intact(store, digest) {
        return Err(GcError::NotRetained {
            what: format!("object {}", digest.hex()),
        });
    }
    let class = match class {
        PinClass::AnalysisView => "analysis_view",
        PinClass::CitedEvidence => "cited_evidence",
    };
    store.connection().execute(
        "INSERT INTO object_pins (class, object_sha256, holder, until_ms, created_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![class, digest.hex(), holder, until_ms, now_ms()],
    )?;
    Ok(store.connection().last_insert_rowid())
}

pub fn release_pin(store: &mut CollaborationStore, pin_id: i64) -> Result<bool, GcError> {
    Ok(store.connection().execute(
        "UPDATE object_pins SET released_ms = ?2 WHERE pin_id = ?1 AND released_ms IS NULL",
        rusqlite::params![pin_id, now_ms()],
    )? == 1)
}
