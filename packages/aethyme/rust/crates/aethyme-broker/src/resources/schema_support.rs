//! Which managed-storage schemas are supported.

use super::*;

pub(super) fn validate_managed_storage_schema_supported(
    conn: &Connection,
) -> Result<(), HostResourceError> {
    preflight_managed_storage_schema_through(conn, MANAGED_STORAGE_SCHEMA_VERSION)?;
    let version: i64 = conn.query_row(
        "SELECT value FROM managed_storage_meta WHERE key='schema_version'",
        [],
        |row| row.get(0),
    )?;
    let mut tables = vec![
        "managed_storage_policies",
        "managed_storage_claims",
        "managed_storage_claim_lineage",
    ];
    if version >= 2 {
        tables.extend([
            "managed_storage_claim_groups",
            "managed_storage_claim_group_members",
        ]);
    }
    if version >= 3 {
        tables.extend([
            "managed_storage_preparation_producers",
            "managed_storage_preparation_steps",
        ]);
    }
    if version >= 4 {
        tables.extend([
            "managed_storage_preparation_settlement_proofs",
            "managed_storage_adoptions",
        ]);
    }
    for table in tables {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [table],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(HostResourceError::InvalidRequest(format!(
                "managed-storage schema {version} is missing {table}"
            )));
        }
    }
    if version == i64::from(MANAGED_STORAGE_SCHEMA_VERSION) {
        validate_managed_storage_schema(conn)?;
    }
    Ok(())
}

pub(super) fn validate_managed_storage_schema(conn: &Connection) -> Result<(), HostResourceError> {
    let version: i64 = conn.query_row(
        "SELECT value FROM managed_storage_meta WHERE key='schema_version'",
        [],
        |row| row.get(0),
    )?;
    if version != i64::from(MANAGED_STORAGE_SCHEMA_VERSION) {
        return Err(HostResourceError::InvalidRequest(format!(
            "unsupported managed storage schema {version}"
        )));
    }
    for table in [
        "managed_storage_claim_groups",
        "managed_storage_claim_group_members",
        "managed_storage_preparation_producers",
        "managed_storage_preparation_steps",
        "managed_storage_preparation_settlement_proofs",
        "managed_storage_adoptions",
    ] {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [table],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(HostResourceError::InvalidRequest(format!(
                "managed-storage schema {version} is missing {table}"
            )));
        }
    }
    for trigger in [
        "managed_storage_preparation_producer_identity_immutable",
        "managed_storage_preparation_producer_state_order",
        "managed_storage_preparation_step_identity_immutable",
        "managed_storage_preparation_step_state_order",
        "managed_storage_preparation_producer_retain",
        "managed_storage_preparation_step_retain",
        "managed_storage_preparation_settlement_proof_insert",
        "managed_storage_preparation_settlement_proof_update",
        "managed_storage_preparation_settlement_proof_delete",
        "managed_storage_adoption_update",
        "managed_storage_adoption_delete",
        "managed_storage_preparation_claim_insert_fence",
        "managed_storage_preparation_claim_update_fence",
        "managed_storage_preparation_claim_delete_fence",
        "managed_storage_preparation_lineage_insert_fence",
        "managed_storage_preparation_lineage_update_fence",
        "managed_storage_preparation_lineage_delete_fence",
        "managed_storage_preparation_group_update_fence",
        "managed_storage_preparation_group_delete_fence",
        "managed_storage_preparation_group_member_insert_fence",
        "managed_storage_preparation_group_member_update_fence",
        "managed_storage_preparation_group_member_delete_fence",
        "managed_storage_preparation_lease_identity_fence",
        "managed_storage_preparation_lease_state_fence",
        "managed_storage_preparation_lease_delete_fence",
        "managed_storage_preparation_allocation_insert_fence",
        "managed_storage_preparation_allocation_update_fence",
        "managed_storage_preparation_allocation_delete_fence",
        "managed_storage_preparation_reaper_skip",
    ] {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='trigger' AND name=?1)",
            [trigger],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(HostResourceError::InvalidRequest(format!(
                "managed-storage schema {version} is missing trigger {trigger}"
            )));
        }
    }
    Ok(())
}
