//! Claiming a registered root and removing it.

use super::*;

impl RemovalClaim {
    /// Delete through the directory handle whose identity this claim proved.
    /// Keep this claim alive through the caller's durable journal update.
    pub(crate) fn remove(
        &mut self,
        deadline: Option<Instant>,
    ) -> io::Result<crate::gc::TreeRemoval> {
        if self.already_absent {
            return Ok(crate::gc::TreeRemoval::Complete);
        }
        let record = &self.record;
        self.tree
            .take()
            .ok_or_else(|| invalid("removal claim has already consumed its directory handle"))?
            .remove_verified_witness(WORKTREE_ROOT_MARKER, deadline, |bytes| {
                marker_owner_matches(record, &decode_marker(bytes)?)?;
                if !origin_is_missing(record)? {
                    return Err(invalid("owning repository reappeared before deletion"));
                }
                Ok(())
            })
    }
}

pub(crate) fn claim_for_removal(
    host_database: &Path,
    root: &Path,
    expected: &str,
) -> Result<RemovalClaim, ClaimError> {
    registry_outside_root(host_database, root)?;
    let claim = registry_lock(host_database, false)?;
    let connection = open_registry(host_database, false)?;
    let key = record_key(root);
    let payload: Option<String> = connection.query_row("SELECT CASE WHEN length(CAST(payload AS BLOB)) <= 8192 THEN payload ELSE NULL END FROM roots WHERE key=?1", [&key], |row| row.get(0)).optional().map_err(invalid)?.flatten();
    let payload = payload.ok_or_else(|| {
        ClaimError::HistoryLost("registered ownership record is missing or oversized".into())
    })?;
    let record =
        decode(&key, &payload).map_err(|error| ClaimError::HistoryLost(error.to_string()))?;
    let fingerprint = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&record).map_err(invalid)?)
    );
    if fingerprint != expected {
        return Err(ClaimError::Revoked(
            "registered ownership record changed".into(),
        ));
    }
    let metadata = match fs::symlink_metadata(root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if absent_on_original_filesystem(root, record.identity.as_ref())? {
                return Ok(RemovalClaim {
                    _lock: claim,
                    already_absent: true,
                    tree: None,
                    record,
                });
            }
            return Err(ClaimError::Unavailable(invalid(
                "root absence could not be proved",
            )));
        }
        Err(error) => return Err(error.into()),
    };
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(ClaimError::Revoked(
            "registered root was replaced by another object".into(),
        ));
    }
    if record.identity.is_none() {
        return Err(invalid("no supported root filesystem identity").into());
    }
    let current_identity = directory_identity(root, &metadata)?;
    if !same_optional_registered_object(record.identity.as_ref(), current_identity.as_ref()) {
        return Err(ClaimError::Revoked(changed_identity_reason(
            "root",
            record.identity.as_ref(),
            current_identity.as_ref(),
        )));
    }
    if let Err(error) = marker_matches(&record) {
        return Err(match error.kind() {
            io::ErrorKind::InvalidData | io::ErrorKind::NotFound => {
                ClaimError::Revoked(format!("owner marker changed: {error}"))
            }
            _ => ClaimError::Unavailable(error),
        });
    }
    if !origin_is_missing(&record)? {
        return Err(ClaimError::Revoked("owning repository reappeared".into()));
    }
    let tree = crate::gc::PinnedTreeRemoval::open(root)?;
    let pinned: crate::gc::TreeObjectIdentity = tree.object_identity()?;
    let current = current_identity
        .as_ref()
        .ok_or_else(|| invalid("no supported current root filesystem identity"))?;
    if pinned.device != current.device
        || pinned.inode != current.inode
        || tree.filesystem_identity()? != current.filesystem
    {
        return Err(ClaimError::Revoked(
            "registered root changed before its removal handle was pinned".into(),
        ));
    }
    Ok(RemovalClaim {
        _lock: claim,
        already_absent: false,
        tree: Some(tree),
        record,
    })
}
