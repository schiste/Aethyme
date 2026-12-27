//! Installing the prerequisite refs and verifying them.

use super::*;

pub(super) fn ensure_recovery_prerequisite_refs_installed(
    repository: &GitRepo,
    expected: &[RecoveryArchivePrerequisiteRef],
    deadline: Instant,
) -> Result<(), String> {
    let expected_map = recovery_prerequisite_ref_map(expected);
    let actual = list_recovery_prerequisite_refs(repository, expected, deadline)?;
    for (name, object_id) in &actual {
        if expected_map.get(name) != Some(object_id) {
            return Err(format!(
                "recovery prerequisite ref {name} has a conflicting object id"
            ));
        }
    }
    let missing = expected
        .iter()
        .filter(|reference| !actual.contains_key(&reference.ref_name))
        .map(|reference| ("create", reference))
        .collect::<Vec<_>>();
    if !missing.is_empty()
        && let Err(first_error) =
            recovery_prerequisite_ref_transaction(repository, &missing, deadline)
    {
        // Another writer may have installed the same complete set in the
        // meantime. Accept only that exact result; never overwrite it.
        let after = list_recovery_prerequisite_refs(repository, expected, deadline)?;
        if after != expected_map {
            return Err(first_error);
        }
    }
    let installed = list_recovery_prerequisite_refs(repository, expected, deadline)?;
    if installed != expected_map {
        return Err(
            "recovery prerequisite refs were not durably installed at their expected object ids"
                .into(),
        );
    }
    Ok(())
}

pub(super) fn verify_recovery_prerequisite_refs_installed(
    repository: &GitRepo,
    expected: &[RecoveryArchivePrerequisiteRef],
    deadline: Instant,
) -> Result<(), String> {
    let actual = list_recovery_prerequisite_refs(repository, expected, deadline)?;
    if actual != recovery_prerequisite_ref_map(expected) {
        return Err(
            "recovery prerequisite refs are missing or differ from their manifest-bound object ids"
                .into(),
        );
    }
    Ok(())
}
