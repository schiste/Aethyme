//! Whether enrollment files are visible to Git.

use super::*;

pub(super) fn check_enrollment_visibility(
    repo: &crate::GitRepo,
    checkout_root: &Path,
) -> Vec<Check> {
    let marker = repo
        .git_common_dir()
        .map(|common| common.join(ACTIVATION_MARKER_RELPATH));
    let activation = match marker.as_ref().map(std::fs::read_to_string) {
        Ok(Ok(content)) if content == ACTIVATION_MARKER_CONTENT => Check {
            id: "certify.shared-activation",
            status: CheckStatus::Pass,
            detail: "shared Git metadata marks broker coordination as required".into(),
        },
        Ok(Ok(_)) => Check {
            id: "certify.shared-activation",
            status: CheckStatus::Fail,
            detail: "shared enrollment marker is invalid; re-run `aethyme broker advanced scaffold`"
                .into(),
        },
        _ => Check {
            id: "certify.shared-activation",
            status: CheckStatus::Warn,
            detail: "shared enrollment marker is absent; sibling worktrees cannot discover local enrollment until `aethyme broker advanced scaffold` runs".into(),
        },
    };
    let activated = activation.status == CheckStatus::Pass;
    let checkout = if !activated {
        Check {
            id: "certify.checkout-enrollment",
            status: CheckStatus::Pass,
            detail: "repository is not activated in shared Git metadata".into(),
        }
    } else {
        match aethyme_config::resolve_config_path(
            &checkout_root.join(aethyme_config::CONFIG_DIR),
            "config",
        ) {
            Ok(Some(_)) => Check {
                id: "certify.checkout-enrollment",
                status: CheckStatus::Pass,
                detail: "this checkout contains the enrollment configuration".into(),
            },
            Ok(None) => Check {
                id: "certify.checkout-enrollment",
                status: CheckStatus::Warn,
                detail: "repository is enrolled locally, but this checkout does not contain the enrollment commit; do not commit or publish from this checkout"
                    .into(),
            },
            Err(error) => Check {
                id: "certify.checkout-enrollment",
                status: CheckStatus::Fail,
                detail: format!("cannot safely resolve enrollment configuration: {error}"),
            },
        }
    };

    let upstream_ref = repo
        .symbolic_ref("refs/remotes/origin/HEAD")
        .or_else(|| repo.tracking_upstream().map(|(name, _)| name));
    let upstream = match (activated, upstream_ref) {
        (false, _) => Check {
            id: "certify.upstream-enrollment",
            status: CheckStatus::Skipped,
            detail: "shared enrollment is not active".into(),
        },
        (true, None) => Check {
            id: "certify.upstream-enrollment",
            status: CheckStatus::Warn,
            detail: "no local remote-default ref is available; fetch and certify again before first publication".into(),
        },
        (true, Some(reference)) => match aethyme_config::candidate_relpaths("config")
            .iter()
            .try_fold(false, |found, relpath| {
                Ok::<_, crate::GitError>(found || repo.path_exists_at(&reference, relpath)?)
            }) {
            Ok(true) => Check {
                id: "certify.upstream-enrollment",
                status: CheckStatus::Pass,
                detail: format!("{reference} contains the enrollment configuration"),
            },
            Ok(false) => Check {
                id: "certify.upstream-enrollment",
                status: CheckStatus::Warn,
                detail: format!(
                    "enrollment is absent from {reference}; sibling worktrees based on upstream remain unenrolled — submit the enrollment and publish it to {reference}"
                ),
            },
            Err(error) => Check {
                id: "certify.upstream-enrollment",
                status: CheckStatus::Warn,
                detail: format!("cannot inspect {reference}: {error}"),
            },
        },
    };
    vec![activation, checkout, upstream]
}

// Only a missing file can be initialized from an empty document.
pub(super) fn read_gitignore(path: &Path, id: &'static str) -> Result<Option<String>, Check> {
    match std::fs::read_to_string(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Check {
            id,
            status: CheckStatus::Fail,
            detail: format!("cannot read .gitignore: {error}"),
        }),
    }
}

pub(super) fn check_gitignore_contract(main_root: &Path) -> Check {
    let existing = match read_gitignore(&main_root.join(".gitignore"), "certify.gitignore") {
        Ok(contents) => contents.unwrap_or_default(),
        Err(check) => return check,
    };
    let managed_block = crate::runtime_paths::managed_gitignore_block();
    let satisfied = gitignore_contract_satisfied(&existing, &managed_block);
    if satisfied {
        Check {
            id: "certify.gitignore",
            status: CheckStatus::Pass,
            detail: ".gitignore covers broker runtime state".into(),
        }
    } else if has_unterminated_managed_gitignore_block(&existing) {
        Check {
            id: "certify.gitignore",
            status: CheckStatus::Warn,
            detail: UNTERMINATED_MANAGED_BLOCK_DETAIL.into(),
        }
    } else {
        Check {
            id: "certify.gitignore",
            status: CheckStatus::Warn,
            detail: ".gitignore is missing broker entries — \
                     `aethyme broker advanced scaffold` appends the managed block"
                .into(),
        }
    }
}
