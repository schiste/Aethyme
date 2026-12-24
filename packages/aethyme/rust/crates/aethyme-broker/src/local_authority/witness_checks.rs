//! Writing the witness and matching it against state.

use super::*;

pub(super) fn write(path: &Path, w: &Witness) -> Result<(), AuthorityError> {
    let bytes = serde_json::to_vec(w)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(AuthorityError::Invalid("witness size".into()));
    }
    let mut file = tempfile::Builder::new()
        .prefix(".epoch-")
        .tempfile_in(path)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist(path.join("witness.json"))
        .map_err(|e| e.error)?;
    sync_directory(path)?;
    Ok(())
}

pub(super) fn fresh_epoch() -> Result<Epoch, AuthorityError> {
    // Reuse the host resource ledger's randomblob nonce pattern. This is a
    // cooperative generation marker, not a signing key or authentication secret.
    let conn = Connection::open_in_memory()?;
    let value: String =
        conn.query_row("SELECT 'sha256:' || lower(hex(randomblob(32)))", [], |r| {
            r.get(0)
        })?;
    Ok(Epoch(value))
}

pub(super) fn bound(conn: &Connection) -> Result<Option<Epoch>, AuthorityError> {
    Ok(conn
        .query_row(
            "SELECT epoch FROM local_authority_state WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .optional()?
        .map(Epoch))
}

pub(super) fn matching(
    conn: &Connection,
    w: &Witness,
    epoch: &Epoch,
) -> Result<(), AuthorityError> {
    if w.status != Status::Active {
        return Err(AuthorityError::Frozen);
    }
    if &w.epoch != epoch || bound(conn)?.as_ref() != Some(epoch) {
        return Err(AuthorityError::Stale);
    }
    Ok(())
}
