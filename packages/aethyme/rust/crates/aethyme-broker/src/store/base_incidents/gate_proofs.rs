//! The gate proof behind a base incident.

use super::*;

pub(crate) struct GateProof {
    pub gate_name: String,
    pub definition_hash: String,
    pub(super) tree_hash: String,
    pub(super) profile: String,
    pub(super) status: String,
    pub(super) failure_class: Option<String>,
    pub(super) exit_code: Option<i64>,
    pub(super) created_at: i64,
    pub(super) cleared: bool,
}

pub(super) fn proof(conn: &rusqlite::Connection, id: i64) -> Result<GateProof, BrokerError> {
    if id <= 0 {
        return Err(invalid("gate run id must be positive"));
    }
    let record = conn
        .query_row(
            "SELECT gate_name, definition_hash, tree_hash, execution_profile_hash,
                status, failure_class, exit_code, created_at, cleared_at
         FROM gate_results WHERE id = ?1",
            [id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<i64>>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, Option<i64>>(8)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| invalid("gate run is missing or was reclaimed"))?;
    let profile = record
        .3
        .filter(|value| {
            value
                .strip_prefix("sha256:")
                .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .ok_or_else(|| {
            invalid(
                "gate run lacks a complete execution-profile digest; rerun a profile-bound gate",
            )
        })?;
    Ok(GateProof {
        gate_name: record.0,
        definition_hash: record.1,
        tree_hash: record.2,
        profile,
        status: record.4,
        failure_class: record.5,
        exit_code: record.6,
        created_at: record.7,
        cleared: record.8.is_some(),
    })
}

impl super::super::BrokerStore {
    pub(crate) fn base_incident_gate_proof(&self, id: i64) -> Result<GateProof, BrokerError> {
        proof(&self.conn, id)
    }

    pub(crate) fn base_incidents(&self) -> Result<Vec<BaseFailureIncident>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM base_failure_incidents ORDER BY id DESC LIMIT ?1"
        ))?;
        let records = stmt.query_map(
            [(MAX_OPEN_BASE_FAILURE_INCIDENTS + RETAIN_RESOLVED_BASE_FAILURE_INCIDENTS) as i64],
            from_row,
        )?;
        records.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }
}
