//! Whether a registered root and its origin still exist.

use super::*;

/// A missing path counts only when its nearest existing real ancestor is on the
/// exact filesystem recorded while the path existed. An unmounted/replaced
/// external volume, symlink or unsupported platform leaves the record unknown.
pub(super) fn absent_on_original_filesystem(
    path: &Path,
    identity: Option<&DirectoryIdentity>,
) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let identity = identity.ok_or_else(|| invalid("no saved filesystem identity"))?;
    for ancestor in path.ancestors().skip(1) {
        match real_directory(ancestor) {
            Ok(metadata) => {
                let actual = directory_identity(ancestor, &metadata)?
                    .ok_or_else(|| invalid("unsupported filesystem identity"))?;
                if identity.same_registered_filesystem(&actual) {
                    return Ok(true);
                }
                if legacy_uuid_recovery_needed(Some(identity), Some(&actual)) {
                    return Err(invalid(
                        "legacy root identity has no saved volume UUID; reviewed identity recovery is required before absence can be proved",
                    ));
                }
                return Err(invalid("original filesystem is unavailable or replaced"));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Err(invalid("no inspectable ancestor"))
}

pub(super) fn root_still_present(record: &RootRecord) -> io::Result<bool> {
    let metadata = match real_directory(&record.root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return absent_on_original_filesystem(&record.root, record.identity.as_ref())
                .map(|absent| !absent);
        }
        Err(error) => return Err(error),
    };
    let current = directory_identity(&record.root, &metadata)?;
    if record.identity.is_none()
        || !same_optional_registered_object(record.identity.as_ref(), current.as_ref())
    {
        return Err(invalid(changed_identity_reason(
            "root",
            record.identity.as_ref(),
            current.as_ref(),
        )));
    }
    marker_matches(record)?;
    Ok(true)
}

pub(crate) fn origin_is_missing(record: &RootRecord) -> io::Result<bool> {
    absent_on_original_filesystem(&record.repository_root, record.origin_identity.as_ref())
}

// Materialize small pages and release the statement before any filesystem IO.
pub(super) fn page(connection: &Connection, after: &str) -> io::Result<Vec<(String, String)>> {
    let mut statement = connection.prepare("SELECT key, CASE WHEN length(CAST(payload AS BLOB)) <= 8192 THEN payload ELSE NULL END FROM roots WHERE key > ?1 ORDER BY key LIMIT 64").map_err(invalid)?;
    let rows = statement
        .query_map([after], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })
        .map_err(invalid)?;
    let mut result = Vec::new();
    for row in rows {
        let (key, payload) = row.map_err(invalid)?;
        if key.len() != 64 {
            return Err(invalid("invalid registry key"));
        }
        result.push((
            key,
            payload.ok_or_else(|| invalid("oversized registry record"))?,
        ));
    }
    Ok(result)
}
