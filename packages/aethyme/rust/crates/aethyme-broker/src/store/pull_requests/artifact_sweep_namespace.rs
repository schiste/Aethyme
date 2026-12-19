use super::*;
use crate::broker::ArtifactSweepNamespaceRegistration as Registration;

enum Registry {
    Final(Registration),
    Vacant(Vec<String>),
}

// Apply the exact same bounded validation before a read-only hit and under
// the writer lock. Never infer membership from a raw substring or stale cache.
fn inspect(conn: &rusqlite::Connection, namespace: &str) -> Result<Registry, BrokerError> {
    let _read = crate::phase_telemetry::span("artifact_sweep_registry_read");
    let stored = conn
        .query_row(
            "SELECT typeof(value), length(CAST(value AS BLOB)),
                        CASE WHEN typeof(value) = 'text'
                                  AND length(CAST(value AS BLOB)) <= ?2
                             THEN CAST(value AS BLOB)
                             ELSE NULL
                        END
                 FROM meta WHERE key = ?1",
            params![
                ARTIFACT_SWEEP_NAMESPACE_REGISTRY_KEY,
                ARTIFACT_SWEEP_NAMESPACE_REGISTRY_MAX_BYTES as i64,
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, Option<Vec<u8>>>(2)?,
                ))
            },
        )
        .optional()?;
    let namespaces = match stored {
        None => Vec::new(),
        Some((kind, Some(length), Some(bytes)))
            if kind == "text"
                && length >= 0
                && length as usize <= ARTIFACT_SWEEP_NAMESPACE_REGISTRY_MAX_BYTES =>
        {
            let Ok(value) = std::str::from_utf8(&bytes) else {
                return Ok(Registry::Final(Registration::InvalidRegistry));
            };
            match serde_json::from_str::<Vec<String>>(value) {
                Ok(namespaces) => namespaces,
                Err(_) => {
                    return Ok(Registry::Final(Registration::InvalidRegistry));
                }
            }
        }
        Some(_) => {
            return Ok(Registry::Final(Registration::InvalidRegistry));
        }
    };
    if namespaces.len() > ARTIFACT_SWEEP_NAMESPACE_REGISTRY_MAX
        || namespaces.iter().any(|value| {
            value.len() != 64
                || !value
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
        || namespaces.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Ok(Registry::Final(Registration::InvalidRegistry));
    }
    if namespaces
        .binary_search_by(|value| value.as_str().cmp(namespace))
        .is_ok()
    {
        return Ok(Registry::Final(Registration::Registered));
    }
    if namespaces.len() == ARTIFACT_SWEEP_NAMESPACE_REGISTRY_MAX {
        return Ok(Registry::Final(Registration::AtCapacity));
    }

    Ok(Registry::Vacant(namespaces))
}

impl BrokerStore {
    /// Atomically register a bounded artifact-sweep namespace. IDs remain in
    /// the registry once created so another context's durable cursor or
    /// interrupted-path queue is never evicted to make room for a new one.
    pub(crate) fn register_artifact_sweep_namespace(
        &mut self,
        namespace: &str,
    ) -> Result<crate::broker::ArtifactSweepNamespaceRegistration, BrokerError> {
        let valid_id = namespace.len() == 64
            && namespace
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        if !valid_id {
            return Ok(crate::broker::ArtifactSweepNamespaceRegistration::InvalidRegistry);
        }

        // The registry is append-only. A committed hit needs no writer lock.
        // On a miss, discard this snapshot and recheck under BEGIN IMMEDIATE
        // so concurrent inserts can neither lose entries nor exceed capacity.
        if let Registry::Final(result) = inspect(&self.conn, namespace)? {
            return Ok(result);
        }
        let transaction = {
            let _begin = crate::phase_telemetry::span("artifact_sweep_registry_begin");
            self.conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?
        };
        let mut namespaces = match inspect(&transaction, namespace)? {
            Registry::Final(result) => return Ok(result),
            Registry::Vacant(namespaces) => namespaces,
        };
        let _insert = crate::phase_telemetry::span("artifact_sweep_registry_insert");
        namespaces.push(namespace.to_string());
        namespaces.sort_unstable();
        let encoded =
            serde_json::to_string(&namespaces).map_err(|error| BrokerError::InvalidEnumValue {
                field: "artifact_sweep_namespace_registry",
                value: error.to_string(),
            })?;
        if encoded.len() > ARTIFACT_SWEEP_NAMESPACE_REGISTRY_MAX_BYTES {
            return Ok(crate::broker::ArtifactSweepNamespaceRegistration::InvalidRegistry);
        }
        transaction.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![ARTIFACT_SWEEP_NAMESPACE_REGISTRY_KEY, encoded],
        )?;
        transaction.commit()?;
        Ok(crate::broker::ArtifactSweepNamespaceRegistration::Registered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_namespace_does_not_need_writer_but_missing_one_does() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("broker.db");
        let mut reader = BrokerStore::open(&database).unwrap();
        let mut writer = BrokerStore::open(&database).unwrap();
        let known = "a".repeat(64);
        let missing = "b".repeat(64);
        assert_eq!(
            reader.register_artifact_sweep_namespace(&known).unwrap(),
            Registration::Registered
        );
        reader.conn.busy_timeout(std::time::Duration::ZERO).unwrap();
        let held = writer
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(
            reader.register_artifact_sweep_namespace(&known).unwrap(),
            Registration::Registered
        );
        assert!(reader.register_artifact_sweep_namespace(&missing).is_err());
        held.rollback().unwrap();
        assert_eq!(
            reader.register_artifact_sweep_namespace(&missing).unwrap(),
            Registration::Registered
        );
        assert_eq!(
            reader
                .meta_get(ARTIFACT_SWEEP_NAMESPACE_REGISTRY_KEY)
                .unwrap()
                .unwrap(),
            serde_json::json!([known, missing]).to_string()
        );
    }
}
