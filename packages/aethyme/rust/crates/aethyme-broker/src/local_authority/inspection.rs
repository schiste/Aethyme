//! Status, observation and the frozen checkpoint.

use super::*;

/// Verify the original freeze checkpoint before the first permanent sensitive
/// marker is published. After that marker exists, idempotent recovery is bound
/// to the marker/request digest instead; quarantine and purge intentionally
/// mutate rows included in this checkpoint.
pub(crate) fn verify_frozen_checkpoint(
    store: &CollaborationStore,
    witness: &Witness,
) -> Result<(), AuthorityError> {
    if witness.status != Status::Frozen || witness.checkpoint.is_none() {
        return Err(AuthorityError::Stale);
    }
    let actual = checkpoint(store.read_connection())?;
    if witness.checkpoint.as_deref() != Some(actual.as_str()) {
        return Err(AuthorityError::Stale);
    }
    Ok(())
}

/// Reading status grants no mutation authority.
pub fn status(store: &CollaborationStore) -> Result<Witness, AuthorityError> {
    read(&directory(store)?)
}

/// Historical status only. Serialized observation cannot acquire a guard.
#[derive(Debug, Serialize)]
pub(crate) struct AuthorityObservation {
    pub state: &'static str,
    pub witness: Option<Witness>,
    pub bound_epoch: Option<String>,
    pub binding_matches: bool,
}

/// Inspect a checked read-only snapshot without initializing authority, opening
/// an ingress lock, changing pragmas, or creating files. Concurrent changes can
/// make this observation stale; the mutation APIs still require their guards.
pub(crate) fn inspect(
    snapshot: &crate::collaboration_state::CollaborationSnapshot,
) -> Result<AuthorityObservation, AuthorityError> {
    let binding = if snapshot.has_table("local_authority_state") {
        bound(snapshot.connection())?
    } else {
        None
    };
    let witness = match read(&directory_for(&snapshot.project_dir)?) {
        Ok(witness) => Some(witness),
        Err(AuthorityError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let binding_matches = witness
        .as_ref()
        .is_some_and(|w| binding.as_ref() == Some(&w.epoch));
    let state = match (&witness, &binding) {
        (None, None) => "unbound",
        (None, Some(_)) => "witness_missing",
        (Some(w), _) if w.status == Status::Frozen => "frozen",
        (Some(_), _) if binding_matches => "active",
        (Some(_), _) => "drift",
    };
    Ok(AuthorityObservation {
        state,
        witness,
        bound_epoch: binding.map(|epoch| epoch.0),
        binding_matches,
    })
}

// Stream a stable checkpoint of authority, roots, wave and budget ledgers.
// Captures and derived context are data, and intentionally do not rotate authority.
pub(super) fn checkpoint(conn: &Connection) -> Result<String, AuthorityError> {
    let tables:Vec<String>=conn.prepare("SELECT name FROM sqlite_master WHERE type='table' AND (name LIKE 'local_%' OR name='resolution_attempts') AND name!='local_authority_state' ORDER BY name")?.query_map([],|r|r.get(0))?.collect::<Result<_,_>>()?;
    let mut digest = Sha256::new();
    digest.update(b"aethyme Local authority checkpoint v0\0");
    for table in tables {
        // sqlite_master names are quoted, not interpolated as unchecked syntax.
        let quoted = table.replace('"', "\"\"");
        let names: Vec<String> = conn
            .prepare(&format!("SELECT * FROM \"{quoted}\""))?
            .column_names()
            .iter()
            .map(|n| n.to_string())
            .collect();
        let order = (1..=names.len())
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let mut stmt = conn.prepare(&format!("SELECT * FROM \"{quoted}\" ORDER BY {order}"))?;
        digest.update(serde_json::to_vec(&(table, names.clone()))?);
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let mut encoded = Vec::new();
            for i in 0..names.len() {
                use rusqlite::types::ValueRef;
                let value = match row.get_ref(i)? {
                    ValueRef::Null => serde_json::json!(["null"]),
                    ValueRef::Integer(v) => serde_json::json!(["integer", v]),
                    ValueRef::Real(v) => serde_json::json!(["real", v.to_bits()]),
                    ValueRef::Text(v) => serde_json::json!(["text", v]),
                    ValueRef::Blob(v) => serde_json::json!(["blob", v]),
                };
                encoded.push(value);
            }
            let bytes = serde_json::to_vec(&encoded)?;
            digest.update((bytes.len() as u64).to_be_bytes());
            digest.update(bytes);
        }
    }
    Ok(format!("sha256:{:x}", digest.finalize()))
}
