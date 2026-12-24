//! Enrolling a project from the command line.

use super::*;

pub(in super::super) fn command(
    main_root: &Path,
    worktree: &Path,
    rest: &[&str],
) -> Result<Output, Failure> {
    match rest {
        ["enroll", flags @ ..] => enroll(worktree, flags),
        ["bind", flags @ ..] => bind(main_root, worktree, flags),
        ["association", association_args @ ..] => {
            super::super::project_association::command(main_root, worktree, association_args)
        }
        _ => Err(Failure::usage(
            "project requires `enroll --commit <full-oid> [--write]`, `bind --confirm <record-id>`, or `association <propose|confirm|revoke>`,",
        )),
    }
}

pub(super) fn enroll(worktree: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let write = rest.contains(&"--write");
    let mut commit_text = None;
    let mut index = 0;
    while index < rest.len() {
        match rest[index] {
            "--write" => index += 1,
            "--commit" => {
                if commit_text.is_some() {
                    return Err(Failure::usage("duplicate --commit"));
                }
                commit_text = Some(
                    *rest
                        .get(index + 1)
                        .ok_or_else(|| Failure::usage("--commit needs a full commit object id"))?,
                );
                index += 2;
            }
            flag if flag.starts_with("--") => {
                return Err(Failure::usage(format!("unknown flag {flag}")));
            }
            _ => return Err(Failure::usage("unexpected project enroll argument")),
        }
    }
    let commit_text = commit_text.ok_or_else(|| {
        Failure::usage("project enroll requires --commit <full-commit-object-id>")
    })?;
    let requested = CommitOid::parse(commit_text)
        .map_err(|_| Failure::usage("--commit must be a full lowercase Git object id"))?;
    let current = archive::pin_commit(worktree, "HEAD")
        .map_err(|error| Failure::domain("git", error.to_string()))?;
    if !is_ancestor(worktree, &requested, &current)? {
        return Err(Failure::refused(
            "anchor_not_committed",
            "the enrollment anchor must be an ancestor of this clone's committed HEAD",
            "choose an explicit full commit already in the checked-out history",
        ));
    }
    let snapshot = archive::snapshot_of_commit(worktree, &requested)
        .map_err(|error| Failure::domain("archive", error.to_string()))?;
    let project_id = match existing_enrollment_project_id(worktree, &current)? {
        Some(project_id) => project_id,
        None => {
            let encoded = super::super::mint_project_id()?;
            ProjectId::parse(&format!("proj:{encoded}"))
                .map_err(|error| Failure::domain("invalid_project_id", error.to_string()))?
        }
    };
    let descriptor = ProjectDescriptor::from_snapshot(project_id, requested.as_str(), &snapshot)
        .map_err(enrollment_descriptor_failure)?;
    let (bytes, record_id) = descriptor.to_record();
    if bytes.len() > aethyme_contracts::experimental_v0::project_identity::MAX_DESCRIPTOR_BYTES {
        return Err(Failure::refused(
            "descriptor_too_large",
            "the canonical project descriptor exceeds the bounded descriptor size",
            "enroll from a smaller committed source snapshot",
        ));
    }

    let written = if write {
        Some(write_descriptor(worktree, &bytes)?)
    } else {
        None
    };
    let parsed: Value = serde_json::from_slice(&bytes)
        .map_err(|error| Failure::domain("invalid_descriptor", error.to_string()))?;
    let value = json!({
        "schema": "aethyme.collab-project-enroll/experimental-v0",
        "project_id": descriptor.project_id().as_str(),
        "project_key_unchanged": true,
        "anchor_commit": requested.as_str(),
        "anchor_snapshot": snapshot.id().as_str(),
        "descriptor_record_id": record_id.as_str(),
        "descriptor": parsed,
        "written": written.is_some(),
        "path": written,
        "config_pointer": PROJECT_DESCRIPTOR_PATH,
        "next_action": CONFIRM_NEXT,
        "grants_authority": false,
    });
    let text = format!(
        "project {} anchored at {}\nsnapshot {}\ndescriptor {}\n{}\n{}
",
        descriptor.project_id(),
        requested.as_str(),
        snapshot.id(),
        record_id,
        written
            .as_ref()
            .map(|path| format!("written to {}", path.display()))
            .unwrap_or_else(|| "descriptor not written; rerun with --write to create it".into()),
        CONFIRM_NEXT,
    );
    Ok((value, text))
}

/// Reuse the logical ProjectId that `collab enroll` encoded in its
/// canonical local key. Arbitrary legacy keys are not interpreted as IDs.
fn existing_enrollment_project_id(
    worktree: &Path,
    current: &CommitOid,
) -> Result<Option<ProjectId>, Failure> {
    // `.aethyme/config` in either format (#1223).
    let Ok(Some(config_text)) = aethyme_config::try_read_config_text_with(
        aethyme_config::CONFIG_DIR,
        "config",
        |relpath| {
            Ok::<_, Failure>(
                archive::raw_file_at_commit(worktree, current, relpath.as_bytes())
                    .map_err(|error| Failure::domain("archive", error.to_string()))?
                    .and_then(|bytes| String::from_utf8(bytes).ok()),
            )
        },
    )?
    else {
        return Ok(None);
    };
    let Ok(config_text) = config_text.toml_text() else {
        return Ok(None);
    };
    let Ok(config) = config_text.parse::<toml::Value>() else {
        return Ok(None);
    };
    let Some(project_key) = config
        .get("collaboration")
        .and_then(toml::Value::as_table)
        .and_then(|table| table.get("project"))
        .and_then(toml::Value::as_str)
    else {
        return Ok(None);
    };
    let Some(encoded) = project_key.strip_prefix("proj-") else {
        return Ok(None);
    };
    Ok(ProjectId::parse(&format!("proj:{encoded}")).ok())
}

fn enrollment_descriptor_failure(error: ProjectIdentityError) -> Failure {
    match &error {
        ProjectIdentityError::TooManyFiles { .. } => Failure::refused(
            "descriptor_too_many_files",
            error.to_string(),
            "enroll a committed source snapshot with no more than the canonical profile file limit",
        ),
        ProjectIdentityError::DescriptorTooLarge { .. } => Failure::refused(
            "descriptor_too_large",
            error.to_string(),
            "enroll a committed source snapshot whose canonical descriptor fits the record limit",
        ),
        _ => Failure::domain("invalid_descriptor", error.to_string()),
    }
}
