//! Preparing a root identity recovery.

use super::*;

pub(super) fn prepare_root_identity_recovery(
    host_database: &Path,
    root: &Path,
    repository_root: &Path,
    repository_key: &str,
    previous_payload: &str,
    identity_reader: &impl Fn(&Path, &Metadata) -> io::Result<Option<DirectoryIdentity>>,
) -> io::Result<PreparedRootIdentityRecovery> {
    require_absolute_recovery_paths(host_database, root, repository_root)?;
    let key = record_key(root);
    let retained = decode(&key, previous_payload)?;
    let was_legacy = retained
        .identity
        .as_ref()
        .is_some_and(|identity| identity.volume_uuid.is_none())
        || retained
            .origin_identity
            .as_ref()
            .is_some_and(|identity| identity.volume_uuid.is_none());
    if !was_legacy {
        return Err(invalid(
            "retained root already has stable volume UUIDs; identity recovery is unnecessary",
        ));
    }

    let observed = observe_recovery_record(
        &retained,
        root,
        repository_root,
        repository_key,
        identity_reader,
    )?;
    let replacement_record = observed.record;
    let owner_marker_payload = observed.owner_marker_payload;
    let replacement_payload = serde_json::to_string(&replacement_record).map_err(invalid)?;
    if replacement_payload.len() > MAX_RECORD_BYTES {
        return Err(invalid(
            "recovered worktree root identity exceeds registry byte limit",
        ));
    }
    let old_payload_sha256 = format!("{:x}", Sha256::digest(previous_payload.as_bytes()));
    let new_payload_sha256 = format!("{:x}", Sha256::digest(replacement_payload.as_bytes()));
    let owner_marker_sha256 = format!("{:x}", Sha256::digest(&owner_marker_payload));
    let root_identity = replacement_record
        .identity
        .as_ref()
        .ok_or_else(|| invalid("recovery target has no root identity"))?;
    let origin_identity = replacement_record
        .origin_identity
        .as_ref()
        .ok_or_else(|| invalid("recovery target has no origin identity"))?;
    let confirmation = format!("{old_payload_sha256}:{new_payload_sha256}:{owner_marker_sha256}");
    Ok(PreparedRootIdentityRecovery {
        plan: RootIdentityRecoveryPlan {
            host_operation_database: host_database.to_path_buf(),
            root: root.to_path_buf(),
            repository_root: repository_root.to_path_buf(),
            repository_key: repository_key.to_string(),
            old_payload_sha256,
            new_payload_sha256,
            owner_marker_sha256,
            root_inode: root_identity.inode,
            root_volume_uuid_hex: format_uuid_hex(&recovery_volume_uuid(root_identity, "root")?),
            origin_inode: origin_identity.inode,
            origin_volume_uuid_hex: format_uuid_hex(&recovery_volume_uuid(
                origin_identity,
                "origin",
            )?),
            historical_uuid_proven: false,
            confirmation,
            applied: false,
        },
        key,
        previous_payload: previous_payload.to_string(),
        replacement_payload,
        replacement_record,
        owner_marker_payload,
    })
}

fn format_uuid_hex(uuid: &[u8; 16]) -> String {
    let digits = b"0123456789abcdef";
    let mut output = String::with_capacity(32);
    for byte in uuid {
        output.push(digits[(*byte >> 4) as usize] as char);
        output.push(digits[(*byte & 0x0f) as usize] as char);
    }
    output
}

pub(super) fn ensure_canonical_marker_payload(
    marker: &WorktreeRootMarker,
    payload: &[u8],
) -> io::Result<()> {
    let compact = serde_json::to_vec(marker).map_err(invalid)?;
    let pretty = serde_json::to_vec_pretty(marker).map_err(invalid)?;
    let mut compact_with_newline = compact.clone();
    compact_with_newline.push(b'\n');
    let mut pretty_with_newline = pretty;
    pretty_with_newline.push(b'\n');
    let canonical = payload == compact.as_slice()
        || payload == compact_with_newline.as_slice()
        || payload == pretty_with_newline.as_slice();
    if canonical {
        Ok(())
    } else {
        Err(invalid(
            "worktree owner marker payload changed; retained history was preserved",
        ))
    }
}

pub(super) fn require_absolute_recovery_paths(
    host_database: &Path,
    root: &Path,
    repository_root: &Path,
) -> io::Result<()> {
    if !host_database.is_absolute() || !root.is_absolute() || !repository_root.is_absolute() {
        return Err(invalid(
            "host database, exact root, and repository root must be absolute paths",
        ));
    }
    Ok(())
}
