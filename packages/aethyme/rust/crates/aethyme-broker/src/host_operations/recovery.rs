//! Recovering, loading and naming operations.

use super::*;

pub(super) fn load_operation(
    conn: &Connection,
    operation_id: &str,
) -> Result<Option<HostOperation>, HostOperationError> {
    let raw = conn
        .query_row(
            "SELECT operation_id, remote_key, provider, effect, status, holder_pid,
                    created_at, updated_at, finished_at
             FROM host_operations WHERE operation_id=?1",
            [operation_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, Option<i64>>(8)?,
                ))
            },
        )
        .optional()?;
    let Some((id, key, provider, effect, status, pid, created, updated, finished)) = raw else {
        return Ok(None);
    };
    Ok(Some(HostOperation {
        operation_id: id,
        remote_key: key,
        provider: OperationProvider::parse(&provider)
            .map_err(|_| HostOperationError::InvalidRemoteKey("invalid stored provider"))?,
        effect: OperationEffect::parse(&effect).map_err(|_| HostOperationError::InvalidEffect)?,
        status: OperationStatus::parse(&status)
            .map_err(|_| HostOperationError::InvalidRemoteKey("invalid stored status"))?,
        holder_pid: pid as u32,
        created_at: created,
        updated_at: updated,
        finished_at: finished,
    }))
}

pub(super) fn random_hex(conn: &Connection, bytes: usize) -> Result<String, HostOperationError> {
    Ok(
        conn.query_row("SELECT lower(hex(randomblob(?1)))", [bytes as i64], |row| {
            row.get(0)
        })?,
    )
}

pub(super) fn validate_remote_key(remote_key: &str) -> Result<(), HostOperationError> {
    if remote_key.is_empty() || remote_key.chars().any(char::is_control) {
        return Err(HostOperationError::InvalidRemoteKey(
            "empty or contains control characters",
        ));
    }
    if !remote_key.starts_with("local:")
        && (remote_key.contains('@')
            || remote_key.contains("://")
            || remote_key.contains('?')
            || remote_key.contains('#'))
    {
        return Err(HostOperationError::InvalidRemoteKey(
            "network identity contains credentials or URL syntax",
        ));
    }
    Ok(())
}
