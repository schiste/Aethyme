//! Keeping the registry within capacity: this removes records.

use super::*;

pub(super) fn maintain_capacity(
    connection: &mut Connection,
    key: &str,
    limit: usize,
) -> io::Result<()> {
    let cursor: String = connection
        .query_row(
            "SELECT value FROM registry_meta WHERE key='prune_cursor'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(invalid)?
        .unwrap_or_default();
    let mut entries = page(connection, &cursor)?;
    if entries.is_empty() && !cursor.is_empty() {
        entries = page(connection, "")?;
    }
    let removable: Vec<_> = entries
        .iter()
        .filter(|(key, payload)| {
            decode(key, payload).is_ok_and(|old| {
                absent_on_original_filesystem(&old.root, old.identity.as_ref()).unwrap_or(false)
            })
        })
        .collect();
    let transaction = connection
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(invalid)?;
    for (key, old_payload) in removable {
        let old = decode(key, old_payload)?;
        // Re-check absence under the writer lock, and compare the exact prior
        // payload so an upsert by a concurrent registrar cannot be pruned.
        if absent_on_original_filesystem(&old.root, old.identity.as_ref())? {
            transaction
                .execute(
                    "DELETE FROM roots WHERE key=?1 AND payload=?2",
                    params![key, old_payload],
                )
                .map_err(invalid)?;
        }
    }
    let count: usize = transaction
        .query_row("SELECT count(*) FROM roots", [], |row| row.get(0))
        .map_err(invalid)?;
    let exists: bool = transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM roots WHERE key=?1)",
            [key],
            |row| row.get(0),
        )
        .map_err(invalid)?;
    let next = entries.last().map_or("", |(key, _)| key.as_str());
    transaction.execute("INSERT INTO registry_meta(key,value) VALUES('prune_cursor',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [next]).map_err(invalid)?;
    if count >= limit && !exists {
        // Persist maintenance progress even when this admission is denied.
        // Otherwise a full registry would retry its first page forever.
        transaction.commit().map_err(invalid)?;
        return Err(invalid(
            "worktree registry is full; retry bounded maintenance or inspect retained root history before admitting more storage",
        ));
    }
    transaction.commit().map_err(invalid)
}
