//! Observing a record whose root identity changed.

use super::*;

pub(super) fn recovery_volume_uuid(
    identity: &DirectoryIdentity,
    object: &str,
) -> io::Result<[u8; 16]> {
    match identity.volume_uuid {
        Some(uuid) if uuid.iter().any(|byte| *byte != 0) => Ok(uuid),
        Some(_) => Err(invalid(format!(
            "current {object} filesystem returned a nil volume UUID"
        ))),
        None => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("current {object} filesystem has no stable volume UUID"),
        )),
    }
}

fn recovery_identity_matches(
    saved: &DirectoryIdentity,
    current: &DirectoryIdentity,
    object: &str,
) -> io::Result<()> {
    if saved.inode != current.inode {
        return Err(invalid(format!(
            "registered {object} inode changed; retained history was preserved"
        )));
    }
    if let Some(saved_uuid) = saved.volume_uuid
        && recovery_volume_uuid(current, object)? != saved_uuid
    {
        return Err(invalid(format!(
            "registered {object} volume UUID changed; retained history was preserved"
        )));
    }
    Ok(())
}

pub(super) fn observe_recovery_record(
    record: &RootRecord,
    root: &Path,
    repository_root: &Path,
    repository_key: &str,
    identity_reader: &impl Fn(&Path, &Metadata) -> io::Result<Option<DirectoryIdentity>>,
) -> io::Result<ObservedRecoveryRecord> {
    if !root.is_absolute() || record.root != root {
        return Err(invalid(
            "the supplied exact root differs from the retained root record",
        ));
    }
    if !repository_root.is_absolute()
        || record.repository_root != repository_root
        || record.repository_key != repository_key
    {
        return Err(invalid(format!(
            "current repository binding differs from the retained root owner; run this from {} ({})",
            record.repository_root.display(),
            record.repository_key,
        )));
    }

    let (marker, marker_payload) = read_marker_with_payload(root)?;
    marker_owner_matches(record, &marker)?;
    ensure_canonical_marker_payload(&marker, &marker_payload)?;

    let saved_root = record
        .identity
        .as_ref()
        .ok_or_else(|| invalid("retained root has no filesystem identity"))?;
    let root_identity = identity_reader(root, &real_directory(root)?)?
        .ok_or_else(|| invalid("current root filesystem identity is unavailable"))?;
    recovery_volume_uuid(&root_identity, "root")?;
    recovery_identity_matches(saved_root, &root_identity, "root")?;

    let saved_origin = record
        .origin_identity
        .as_ref()
        .ok_or_else(|| invalid("retained origin has no filesystem identity"))?;
    let origin_identity = identity_reader(repository_root, &real_directory(repository_root)?)?
        .ok_or_else(|| invalid("current origin filesystem identity is unavailable"))?;
    recovery_volume_uuid(&origin_identity, "origin")?;
    recovery_identity_matches(saved_origin, &origin_identity, "origin")?;

    Ok(ObservedRecoveryRecord {
        record: RootRecord {
            identity: Some(root_identity),
            origin_identity: Some(origin_identity),
            ..record.clone()
        },
        owner_marker_payload: marker_payload,
    })
}
