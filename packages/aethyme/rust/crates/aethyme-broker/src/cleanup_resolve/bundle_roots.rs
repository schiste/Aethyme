//! The prerequisite refs and roots of a recovery bundle.

use super::*;

pub(super) fn recovery_archive_prerequisite_refs(
    session_id: i64,
    retirement_digest: &str,
    delivery_targets: &[String],
) -> Result<Vec<RecoveryArchivePrerequisiteRef>, String> {
    if session_id <= 0 || !valid_sha256(retirement_digest) {
        return Err(
            "cannot name archive prerequisite refs from an invalid retirement identity".into(),
        );
    }
    let target_digest = delivery_targets_sha256(delivery_targets)?;
    let object_ids = delivery_targets
        .iter()
        .map(String::as_str)
        .collect::<std::collections::BTreeSet<_>>();
    if object_ids.is_empty() {
        return Err("retirement archive has no delivery prerequisites to pin".into());
    }
    if object_ids.len() > MAX_RECOVERY_ARCHIVE_PREREQUISITE_REFS {
        return Err(format!(
            "delivery snapshot has {} distinct prerequisites; the supported limit is {}",
            object_ids.len(),
            MAX_RECOVERY_ARCHIVE_PREREQUISITE_REFS
        ));
    }
    if object_ids
        .iter()
        .any(|object_id| !valid_git_object_id(object_id))
    {
        return Err("delivery snapshot contains an invalid prerequisite object id".into());
    }
    Ok(object_ids
        .into_iter()
        .enumerate()
        .map(|(index, object_id)| RecoveryArchivePrerequisiteRef {
            ref_name: format!(
                "refs/aethyme/recovery-prerequisites/v1/{session_id}/{retirement_digest}/{target_digest}/{index}"
            ),
            object_id: object_id.to_owned(),
        })
        .collect())
}

pub(super) fn recovery_bundle_roots(plan: &CleanupResolvePlan) -> Vec<(String, String)> {
    if is_retirement_archive_schema(plan.recovery_archive_schema_version) {
        return plan
            .recovery_root_proofs
            .iter()
            .filter(|proof| !proof.available_from_delivery)
            .map(|proof| (proof.ref_name.clone(), proof.object_id.clone()))
            .collect();
    }
    if plan.unlanded_commits.is_empty() {
        Vec::new()
    } else {
        vec![("HEAD".to_owned(), plan.head.clone())]
    }
}

pub(super) fn recovery_bundle_refs(plan: &CleanupResolvePlan) -> Vec<String> {
    recovery_bundle_roots(plan)
        .into_iter()
        .filter_map(|(name, _)| (name != "HEAD").then_some(name))
        .collect()
}

pub(super) fn recovery_bundle_roots_from_manifest(
    manifest: &StoredManifest,
) -> Result<Vec<(String, String)>, String> {
    if is_retirement_archive_schema(manifest.schema_version) {
        let proofs = manifest
            .recovery_root_proofs
            .as_ref()
            .ok_or_else(|| "retirement archive is missing its recovery root proofs".to_owned())?;
        let digest = recovery_root_proofs_sha256(proofs)?;
        if Some(digest.as_str()) != manifest.recovery_root_proofs_sha256.as_deref() {
            return Err(
                "recovery roots or their delivery availability changed in the manifest".into(),
            );
        }
        return Ok(proofs
            .iter()
            .filter(|proof| !proof.available_from_delivery)
            .map(|proof| (proof.ref_name.clone(), proof.object_id.clone()))
            .collect());
    }
    if manifest.unlanded_commits.is_empty() {
        Ok(Vec::new())
    } else {
        Ok(vec![("HEAD".to_owned(), manifest.head.clone())])
    }
}
