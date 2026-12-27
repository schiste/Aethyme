//! Listing and updating the prerequisite refs.

use super::*;

/// [`list_recovery_prerequisite_refs`]'s refusal of what it read, unlike a
/// failure to read it.
pub(super) const MALFORMED_PREREQUISITE_NAMESPACE: &str =
    "recovery prerequisite namespace contains a malformed or symbolic ref";

pub(super) fn list_recovery_prerequisite_refs(
    repository: &GitRepo,
    expected: &[RecoveryArchivePrerequisiteRef],
    deadline: Instant,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let Some(first) = expected.first() else {
        return Err("schema v6 retirement archive has no prerequisite refs".into());
    };
    let (prefix, _) = first
        .ref_name
        .rsplit_once('/')
        .ok_or_else(|| "schema v6 prerequisite ref has no sequence component".to_owned())?;
    let prefix = format!("{prefix}/");
    if expected
        .iter()
        .any(|reference| !reference.ref_name.starts_with(&prefix))
    {
        return Err("schema v6 prerequisite refs do not share one exact namespace".into());
    }
    let mut command = crate::git::git_command();
    command
        .args([
            "for-each-ref",
            "--format=%(refname) %(objectname) %(symref)",
        ])
        .arg(&prefix)
        .current_dir(repository.root())
        .env("GIT_OPTIONAL_LOCKS", "0");
    let output = run_recovery_git_output_limited(
        &mut command,
        deadline,
        "recovery prerequisite ref inspection",
    )?;
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| "recovery prerequisite ref inspection returned non-UTF-8 output".to_owned())?;
    let mut refs = std::collections::BTreeMap::new();
    for line in text.lines() {
        let mut fields = line.splitn(3, ' ');
        let name = fields.next().unwrap_or_default();
        let object_id = fields.next().unwrap_or_default();
        let symbolic_target = fields.next().unwrap_or_default();
        if !name.starts_with(&prefix)
            || !valid_git_object_id(object_id)
            || !symbolic_target.is_empty()
            || refs.insert(name.to_owned(), object_id.to_owned()).is_some()
        {
            return Err(MALFORMED_PREREQUISITE_NAMESPACE.into());
        }
    }
    Ok(refs)
}

pub(super) fn recovery_prerequisite_ref_map(
    refs: &[RecoveryArchivePrerequisiteRef],
) -> std::collections::BTreeMap<String, String> {
    refs.iter()
        .map(|reference| (reference.ref_name.clone(), reference.object_id.clone()))
        .collect()
}

pub(super) fn recovery_prerequisite_ref_transaction(
    repository: &GitRepo,
    operations: &[(&str, &RecoveryArchivePrerequisiteRef)],
    deadline: Instant,
) -> Result<(), String> {
    if operations.is_empty() {
        return Ok(());
    }
    let mut input = String::from("start\noption no-deref\n");
    for (operation, reference) in operations {
        if !matches!(*operation, "create" | "delete")
            || !reference
                .ref_name
                .starts_with("refs/aethyme/recovery-prerequisites/v1/")
            || !valid_git_object_id(&reference.object_id)
        {
            return Err("refused malformed recovery prerequisite ref transaction".into());
        }
        input.push_str(operation);
        input.push(' ');
        input.push_str(&reference.ref_name);
        input.push(' ');
        input.push_str(&reference.object_id);
        input.push('\n');
    }
    input.push_str("prepare\ncommit\n");
    let mut command = crate::git::git_command();
    command
        .args([
            "-c",
            "core.fsync=reference",
            "-c",
            "core.fsyncMethod=fsync",
            "update-ref",
            "--stdin",
        ])
        .current_dir(repository.root())
        .env("GIT_OPTIONAL_LOCKS", "0");
    run_recovery_git_output_with_input_limited(
        &mut command,
        input.as_bytes(),
        deadline,
        "recovery prerequisite ref transaction",
    )?;
    Ok(())
}
