//! Building the witness of a primary root.

use super::*;

/// Build a held, read-only witness for one exact repository primary root.
/// Every matching retained root row and owner marker is revalidated while the
/// host registry lock is held. A partial registry inventory is a refusal.
pub(crate) fn artifact_use_primary_root_witness_guard(
    host_database: &Path,
    primary_root: &Path,
    repository_key: &str,
) -> io::Result<ArtifactUsePrimaryRootWitnessGuard> {
    if repository_key.is_empty() {
        return Err(invalid("repository key is empty"));
    }
    let primary_root = primary_root.canonicalize()?;
    let lock = registry_lock(host_database, false)?;
    let witness =
        build_artifact_use_primary_root_witness(host_database, &primary_root, repository_key)?;
    Ok(ArtifactUsePrimaryRootWitnessGuard {
        host_database: host_database.to_path_buf(),
        _registry_lock: lock,
        witness,
    })
}

pub(super) fn build_artifact_use_primary_root_witness(
    host_database: &Path,
    primary_root: &Path,
    repository_key: &str,
) -> io::Result<ArtifactUsePrimaryRootWitness> {
    let primary_root = primary_root.canonicalize()?;
    let metadata = real_directory(&primary_root)?;
    let current_identity = directory_identity(&primary_root, &metadata)?
        .ok_or_else(|| invalid("primary root filesystem identity is unavailable"))?;
    let inventory = inventory(host_database, None);
    if !inventory.complete {
        return Err(invalid(format!(
            "worktree registry inventory is incomplete: {}",
            inventory.issues.join("; ")
        )));
    }
    let connection = open_registry(host_database, false)?;

    let mut rows = Vec::new();
    for candidate in inventory.roots.iter().filter(|record| {
        record.repository_key == repository_key && record.repository_root == primary_root
    }) {
        let payload = retained_registration(&connection, &candidate.root)?
            .ok_or_else(|| invalid("matching retained root row disappeared under registry lock"))?;
        let record = validate_retained_registration(&candidate.root, &payload)?;
        if &record != candidate
            || record.repository_key != repository_key
            || record.repository_root != primary_root
        {
            return Err(invalid(
                "retained root registration changed repository binding",
            ));
        }
        let origin_identity = record
            .origin_identity
            .clone()
            .ok_or_else(|| invalid("retained root has no origin identity"))?;
        if !origin_identity.same_registered_object(&current_identity) {
            return Err(invalid(
                "retained root origin does not match the current primary identity",
            ));
        }
        let (marker, marker_bytes) = read_marker_with_payload(&record.root)?;
        marker_owner_matches(&record, &marker)?;
        rows.push(ArtifactUseRootRowWitness {
            root: record.root,
            payload_sha256: format!("{:x}", Sha256::digest(payload.as_bytes())),
            owner_marker_sha256: format!("{:x}", Sha256::digest(&marker_bytes)),
            origin_identity,
        });
    }
    rows.sort_by(|left, right| left.root.cmp(&right.root));
    Ok(ArtifactUsePrimaryRootWitness {
        primary_root,
        repository_key: repository_key.to_owned(),
        current_identity,
        rows,
    })
}

pub(crate) fn ownership_fingerprint(record: &RootRecord) -> io::Result<String> {
    if !root_still_present(record)? || !origin_is_missing(record)? {
        return Err(invalid("root is no longer an orphan"));
    }
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(record).map_err(invalid)?)
    ))
}
