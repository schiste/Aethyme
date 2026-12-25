//! Recording an admitted registration.

use super::*;

impl RegistrationAdmission {
    pub(crate) fn record(
        mut self,
        root: &Path,
        marker: &WorktreeRootMarker,
        source: WorktreeRootSource,
    ) -> io::Result<()> {
        let root = fs::canonicalize(root)?;
        if root != self.root {
            return Err(invalid("worktree root changed after storage admission"));
        }
        let actual = read_marker(&root)?;
        if actual.schema_version != marker.schema_version
            || actual.repository_key != marker.repository_key
            || actual.repository_root != marker.repository_root
        {
            return Err(invalid("worktree marker differs from admission owner"));
        }
        let record = RootRecord {
            schema_version: 1,
            root: root.clone(),
            repository_key: marker.repository_key.clone(),
            repository_root: marker.repository_root.clone(),
            source,
            identity: directory_identity(&root, &real_directory(&root)?)?,
            origin_identity: directory_identity(
                &marker.repository_root,
                &real_directory(&marker.repository_root)?,
            )?,
        };
        let payload = serde_json::to_string(&record).map_err(invalid)?;
        if payload.len() > MAX_RECORD_BYTES {
            return Err(invalid(
                "worktree root identity exceeds registry byte limit",
            ));
        }
        let transaction = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(invalid)?;
        if retained_registration(&transaction, &root)? != self.existing_payload {
            return Err(invalid("retained root history changed after admission"));
        }
        if let Some(previous) = &self.existing_payload {
            let retained = validate_retained_registration(&root, previous)?;
            if !same_optional_registered_object(
                retained.identity.as_ref(),
                record.identity.as_ref(),
            ) || !same_optional_registered_object(
                retained.origin_identity.as_ref(),
                record.origin_identity.as_ref(),
            ) || record.repository_key != retained.repository_key
                || record.repository_root != retained.repository_root
            {
                return Err(invalid(
                    "new root observation differs from retained identity or owner",
                ));
            }
            if (retained.identity.is_none() || retained.origin_identity.is_none())
                && previous != &payload
            {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "unsupported filesystem identity permits only unchanged retained history",
                ));
            }
        }
        marker_matches(&record)?;
        let current_root = directory_identity(&root, &real_directory(&root)?)?;
        if !same_optional_registered_object(record.identity.as_ref(), current_root.as_ref()) {
            return Err(invalid("root changed during registration"));
        }
        match self.existing_payload {
            Some(previous) if previous == payload => {}
            Some(previous) => {
                let updated = transaction
                    .execute(
                        "UPDATE roots SET payload=?1 WHERE key=?2 AND payload=?3",
                        params![payload, record_key(&root), previous],
                    )
                    .map_err(invalid)?;
                if updated != 1 {
                    return Err(invalid("retained root history changed before update"));
                }
            }
            None => {
                transaction
                    .execute(
                        "INSERT INTO roots(key,payload) VALUES(?1,?2)",
                        params![record_key(&root), payload],
                    )
                    .map_err(invalid)?;
            }
        }
        transaction.commit().map_err(invalid)
    }
}

pub(super) fn retained_registration(
    connection: &Connection,
    root: &Path,
) -> io::Result<Option<String>> {
    let payload: Option<Option<String>> = connection.query_row(
        "SELECT CASE WHEN length(CAST(payload AS BLOB)) <= 8192 THEN payload ELSE NULL END FROM roots WHERE key=?1",
        [record_key(root)], |row| row.get(0),
    ).optional().map_err(invalid)?;
    match payload {
        Some(Some(payload)) => Ok(Some(payload)),
        Some(None) => Err(invalid("oversized retained root history")),
        None => Ok(None),
    }
}

pub(super) fn validate_retained_registration(root: &Path, payload: &str) -> io::Result<RootRecord> {
    let retained = decode(&record_key(root), payload)?;
    marker_matches(&retained)?;
    let current_root = directory_identity(root, &real_directory(root)?)?;
    if !same_optional_registered_object(retained.identity.as_ref(), current_root.as_ref()) {
        return Err(invalid(format!(
            "{}; retained history was preserved",
            changed_identity_reason("root", retained.identity.as_ref(), current_root.as_ref(),)
        )));
    }
    let current_origin = directory_identity(
        &retained.repository_root,
        &real_directory(&retained.repository_root)?,
    )?;
    if !same_optional_registered_object(retained.origin_identity.as_ref(), current_origin.as_ref())
    {
        return Err(invalid(format!(
            "{}; retained history was preserved",
            changed_identity_reason(
                "origin",
                retained.origin_identity.as_ref(),
                current_origin.as_ref(),
            )
        )));
    }
    Ok(retained)
}
