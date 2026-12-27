//! Migrating a writable store.

use super::*;

pub(super) fn migrate_managed_storage_schema(
    tx: &rusqlite::Transaction<'_>,
) -> Result<(), HostResourceError> {
    let mut version: i64 = tx.query_row(
        "SELECT value FROM managed_storage_meta WHERE key='schema_version'",
        [],
        |row| row.get(0),
    )?;
    if version == i64::from(MANAGED_STORAGE_SCHEMA_VERSION) {
        return validate_managed_storage_schema(tx);
    }
    if version == 1 {
        tx.execute_batch(MANAGED_STORAGE_GROUP_SCHEMA)?;
        let updated = tx.execute(
            "UPDATE managed_storage_meta SET value=2
             WHERE key='schema_version' AND value=1",
            [],
        )?;
        if updated != 1 {
            return Err(HostResourceError::InvalidRequest(
                "managed-storage schema changed during its v1-to-v2 migration".into(),
            ));
        }
        version = 2;
    }
    if version == 2 {
        tx.execute_batch(MANAGED_STORAGE_PRODUCER_SCHEMA)?;
        let updated = tx.execute(
            "UPDATE managed_storage_meta SET value=?1
             WHERE key='schema_version' AND value=2",
            [3_i64],
        )?;
        if updated != 1 {
            return Err(HostResourceError::InvalidRequest(
                "managed-storage schema changed during its v2-to-v3 migration".into(),
            ));
        }
        version = 3;
    }
    if version == 3 {
        tx.execute_batch(MANAGED_STORAGE_PREPARATION_SETTLEMENT_PROOF_SCHEMA)?;
        tx.execute_batch(MANAGED_STORAGE_PREPARATION_SETTLEMENT_TRIGGER_DROP)?;
        tx.execute_batch(&managed_storage_producer_fence_schema())?;
        tx.execute_batch(MANAGED_STORAGE_ADOPTION_SCHEMA)?;
        let updated = tx.execute(
            "UPDATE managed_storage_meta SET value=?1
             WHERE key='schema_version' AND value=3",
            [i64::from(MANAGED_STORAGE_SCHEMA_VERSION)],
        )?;
        if updated != 1 {
            return Err(HostResourceError::InvalidRequest(
                "managed-storage schema changed during its v3-to-v4 migration".into(),
            ));
        }
        version = i64::from(MANAGED_STORAGE_SCHEMA_VERSION);
    }
    if version != i64::from(MANAGED_STORAGE_SCHEMA_VERSION) {
        return Err(HostResourceError::InvalidRequest(format!(
            "unsupported managed storage schema {version}"
        )));
    }
    validate_managed_storage_schema(tx)
}

pub(super) fn migrate_writable_schema(conn: &mut Connection) -> Result<(), HostResourceError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    preflight_existing_store_versions(&tx)?;
    tx.execute_batch(SCHEMA)?;
    // Additive and versionless: older binaries never read or write waiter
    // rows, and their schema validation ignores unknown tables, so this keeps
    // the shared store at its current version.
    tx.execute_batch(wait_queue::RESOURCE_WAITER_SCHEMA)?;
    let version = store_schema_version(&tx)?;
    match version {
        1 => {
            tx.execute_batch(SUPERVISED_HOLD_MIGRATION)?;
            tx.execute(
                "UPDATE meta SET value=?1 WHERE key='schema_version'",
                [i64::from(HOST_RESOURCE_STORE_SCHEMA_VERSION)],
            )?;
        }
        version if version == HOST_RESOURCE_STORE_SCHEMA_VERSION => {}
        version => {
            return Err(HostResourceError::InvalidRequest(format!(
                "unsupported host schema {version}"
            )));
        }
    }
    validate_schema(&tx)?;
    validate_managed_storage_schema_supported(&tx)?;
    open_schema::finish(&tx)?;
    tx.commit()?;
    Ok(())
}

pub(super) fn store_schema_version(conn: &Connection) -> Result<u32, HostResourceError> {
    let version: i64 = conn.query_row(
        "SELECT value FROM meta WHERE key='schema_version'",
        [],
        |row| row.get(0),
    )?;
    u32::try_from(version).map_err(|_| {
        HostResourceError::InvalidRequest(format!("unsupported host schema {version}"))
    })
}

pub(super) fn has_supervised_capacity_hold(
    conn: &Connection,
    lease_id: &str,
    generation: u64,
) -> Result<bool, HostResourceError> {
    if store_schema_version(conn)? < HOST_RESOURCE_STORE_SCHEMA_VERSION {
        return Ok(false);
    }
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM resource_supervised_capacity_holds \
         WHERE lease_id=?1 AND generation=?2)",
        params![lease_id, generation as i64],
        |row| row.get(0),
    )?)
}
