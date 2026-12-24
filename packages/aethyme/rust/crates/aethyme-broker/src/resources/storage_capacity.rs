//! Sums and row limits of managed storage.

use super::*;

pub(super) fn sql_u64(value: i64) -> Result<u64, rusqlite::Error> {
    u64::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, value))
}

pub(super) fn managed_storage_sum<P>(
    conn: &Connection,
    sql: &str,
    params: P,
) -> Result<u64, HostResourceError>
where
    P: rusqlite::Params,
{
    let value: i64 = conn.query_row(sql, params, |row| row.get(0))?;
    u64::try_from(value).map_err(|_| {
        HostResourceError::InvalidRequest(
            "managed storage ledger contains a negative byte count".into(),
        )
    })
}

pub(super) fn ensure_managed_storage_row_capacity(
    conn: &Connection,
    repository: &str,
    row_limit: i64,
) -> Result<(), HostResourceError> {
    if row_limit < 0 {
        return Err(HostResourceError::InvalidRequest(
            "managed storage row limit cannot be negative".into(),
        ));
    }
    let rows: i64 = conn.query_row(
        "SELECT
             (SELECT COUNT(*) FROM managed_storage_policies WHERE repository=?1)
             + (SELECT COUNT(*) FROM managed_storage_claims WHERE repository=?1)",
        [repository],
        |row| row.get(0),
    )?;
    if rows >= row_limit {
        return Err(managed_storage_refusal(
            "managed_storage_ledger_capacity",
            &format!(
                "repository {repository:?} already has {rows} managed-storage ledger rows; the per-repository limit is {row_limit}, and claim tombstones are retained for idempotency"
            ),
        ));
    }
    Ok(())
}
