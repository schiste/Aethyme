//! Refuse collaboration writes while an older configuration is unresolved.

use super::*;

/// The collaboration fence on a database: raised, or required by the
/// committed config but not yet raised.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CollaborationFence {
    /// The floor in force (`active`), or the one to be raised (`pending`).
    pub min_compatible_schema: i64,
    pub reason: String,
    /// The config that required it: `committed` (the fetched default
    /// branch's `.aethyme/config.toml`).
    pub source: String,
    /// `active` once raised; `pending` while required but not yet raised,
    /// because this open is read-only or the write failed.
    pub state: &'static str,
}

impl CollaborationFence {
    /// Required by the committed config, not yet raised.
    pub fn pending() -> Self {
        Self {
            min_compatible_schema: COLLABORATION_FENCE_SCHEMA,
            reason: COLLABORATION_FENCE_REASON.into(),
            source: "committed".into(),
            state: "pending",
        }
    }

    pub(crate) fn pending_unresolved_config() -> Self {
        Self {
            min_compatible_schema: COLLABORATION_FENCE_SCHEMA,
            reason: COLLABORATION_FENCE_UNRESOLVED_REASON.into(),
            source: "committed".into(),
            state: "pending",
        }
    }
}

/// Read the fence in one query: the floor, the reason and the source.
pub fn collaboration_fence(conn: &Connection) -> Result<Option<CollaborationFence>, BrokerError> {
    let (minimum, reason, source): (Option<String>, Option<String>, Option<String>) = conn
        .query_row(
            "SELECT (SELECT value FROM meta WHERE key = 'min_compatible_schema'),
                    (SELECT value FROM meta WHERE key = 'collaboration_fence'),
                    (SELECT value FROM meta WHERE key = 'collaboration_fence_source')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
    let minimum = minimum.and_then(|value| value.parse::<i64>().ok());
    Ok(match (minimum, reason) {
        (Some(minimum), Some(reason)) if minimum >= COLLABORATION_FENCE_SCHEMA => {
            Some(CollaborationFence {
                min_compatible_schema: minimum,
                reason,
                source: source.unwrap_or_else(|| "unknown".into()),
                state: "active",
            })
        }
        _ => None,
    })
}

/// Raise the floor to [`COLLABORATION_FENCE_SCHEMA`] and record why and from
/// which config, in one transaction that rolls back on any failure, so a
/// failed raise never leaves the connection holding a write lock. Never
/// lowers a higher floor and never replaces a recorded reason or source.
pub fn raise_collaboration_fence(conn: &Connection, source: &str) -> Result<(), BrokerError> {
    let transaction = conn.unchecked_transaction()?;
    transaction.execute(
        "INSERT INTO meta (key, value) VALUES ('min_compatible_schema', ?1)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value
         WHERE CAST(meta.value AS INTEGER) < CAST(excluded.value AS INTEGER)",
        [COLLABORATION_FENCE_SCHEMA.to_string()],
    )?;
    for (key, value) in [
        ("collaboration_fence", COLLABORATION_FENCE_REASON),
        ("collaboration_fence_source", source),
    ] {
        transaction.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO NOTHING",
            [key, value],
        )?;
    }
    transaction.commit()?;
    Ok(())
}
