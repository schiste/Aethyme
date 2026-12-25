//! Removing prerequisite refs once their archive is removed.

use super::*;

impl Broker {
    /// Release v6 incremental-bundle prerequisite refs only after the caller
    /// has removed the complete archive tree. Every ref is deleted with its
    /// manifest-bound expected OID in one Git ref transaction.
    pub(crate) fn release_recovery_archive_prerequisite_refs_after_removal(
        &self,
        archive: &OwnedRecoveryArchive,
    ) -> Result<(), String> {
        let root = self.recovery_archive_root_of(&archive.path).ok();
        remove_recovery_prerequisite_refs_after_archive_removal(
            self.repo_handle(),
            archive,
            root.as_deref(),
        )
    }
}

fn remove_recovery_prerequisite_refs_after_archive_removal(
    repository: &GitRepo,
    archive: &OwnedRecoveryArchive,
    archive_root: Option<&Path>,
) -> Result<(), String> {
    match std::fs::symlink_metadata(&archive.path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("cannot confirm archive removal: {error}")),
        Ok(_) => return Err("archive tree still exists; prerequisite refs were retained".into()),
    }
    if archive.prerequisite_refs.is_empty() {
        return Ok(());
    }
    let retirement_digest = archive
        .retirement_digest
        .as_deref()
        .ok_or_else(|| "archive prerequisite refs have no retirement digest".to_owned())?;
    let expected = recovery_archive_prerequisite_refs(
        archive.session_id,
        retirement_digest,
        &archive.prerequisite_targets,
    )?;
    if expected != archive.prerequisite_refs {
        return Err(
            "archive prerequisite refs no longer match their verified archive identity".into(),
        );
    }
    let deadline = recovery_bundle_deadline()?;
    match archive_root {
        Some(root) => {
            if !archive
                .path
                .parent()
                .is_some_and(|parent| same_path(parent, root))
            {
                return Err(
                    "archive path no longer belongs directly under the configured recovery root; prerequisite refs were retained".into(),
                );
            }
            refuse_duplicate_recovery_prerequisite_refs(root, &archive.path, &expected, deadline)?;
        }
        None if archive.path.parent().is_some_and(|parent| parent.exists()) => {
            return Err(
                "configured recovery root is missing while its archive parent still exists; prerequisite refs were retained".into(),
            );
        }
        None => {}
    }
    let actual = list_recovery_prerequisite_refs(repository, &expected, deadline)?;
    let expected_map = recovery_prerequisite_ref_map(&expected);
    for (name, object_id) in &actual {
        if expected_map.get(name) != Some(object_id) {
            return Err(format!(
                "recovery prerequisite ref {name} changed; no prerequisite refs were removed"
            ));
        }
    }
    let present = expected
        .iter()
        .filter(|reference| actual.contains_key(&reference.ref_name))
        .map(|reference| ("delete", reference))
        .collect::<Vec<_>>();
    recovery_prerequisite_ref_transaction(repository, &present, deadline)?;
    if !list_recovery_prerequisite_refs(repository, &expected, deadline)?.is_empty() {
        return Err(
            "recovery prerequisite refs remain after their exact removal transaction".into(),
        );
    }
    Ok(())
}
