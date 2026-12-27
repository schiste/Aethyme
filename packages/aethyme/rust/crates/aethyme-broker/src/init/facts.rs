//! Collecting the repository-local facts certification reads.

use super::*;

/// Collect the repository-local facts used by [`certify`] without opening or
/// creating broker storage.
pub fn certification_facts(repo_hint: &Path) -> Result<CertificationFacts, BrokerOpError> {
    let mut checks = Vec::new();

    checks.push(check_git_version());
    checks.push(check_git_output());
    let (repo, checkout_root, main_root, source_head) = match crate::GitRepo::discover(repo_hint) {
        Ok(repo) => {
            let checkout_root = repo.root().to_path_buf();
            let main_root = repo.main_root()?;
            checks.push(Check {
                id: "certify.git-repo",
                status: CheckStatus::Pass,
                detail: "inside a git repository".into(),
            });
            let source_head = match repo.head_commit() {
                Ok(head) => {
                    checks.push(Check {
                        id: "certify.head-commit",
                        status: CheckStatus::Pass,
                        detail: "repository has at least one commit".into(),
                    });
                    Some(head)
                }
                Err(_) => {
                    checks.push(Check {
                        id: "certify.head-commit",
                        status: CheckStatus::Fail,
                        detail: "no commits yet — the broker needs a HEAD to diff against; \
                                 make an initial commit"
                            .into(),
                    });
                    None
                }
            };
            (repo, checkout_root, main_root, source_head)
        }
        Err(_) => {
            checks.push(Check {
                id: "certify.git-repo",
                status: CheckStatus::Fail,
                detail: "not a git repository — run `git init` and make one commit".into(),
            });
            return Ok(CertificationFacts {
                checks,
                repository: None,
            });
        }
    };
    checks.push(check_binary_shadowing());
    checks.push(check_binary_version(&main_root));

    checks.push(
        match aethyme_config::resolve_config_path(
            &checkout_root.join(aethyme_config::CONFIG_DIR),
            "gates",
        ) {
            Ok(Some(_)) => validate_gates(&checkout_root),
            Ok(None) => Check {
                id: "certify.gates",
                status: CheckStatus::Warn,
                detail: "no gates.toml — broker runs conflict-only (no verification); \
                     `aethyme broker advanced gates draft` can draft one"
                    .into(),
            },
            Err(error) => Check {
                id: "certify.gates",
                status: CheckStatus::Fail,
                detail: format!("cannot safely resolve gates configuration: {error}"),
            },
        },
    );
    checks.push(check_config_valid(&checkout_root));
    checks.push(check_retention_policy(&checkout_root));
    checks.extend(check_enrollment_visibility(&repo, &checkout_root));
    checks.push(check_gitignore_contract(&checkout_root));
    checks.push(Check {
        id: "certify.agents-protocol",
        status: protocol_status(&checkout_root),
        detail: protocol_detail(&checkout_root),
    });
    checks.push(check_graph_enrollment(&checkout_root));

    Ok(CertificationFacts {
        checks,
        repository: Some(CertificationRepository {
            checkout_root,
            main_root,
            source_head,
        }),
    })
}

pub(super) fn retention_certification_check(retention: &crate::GcHealth) -> Check {
    let pending = retention.pending_recovery_digest.is_some();
    let eligible = retention.candidate_rows
        + retention.candidate_files
        + retention.candidate_worktrees
        + retention.candidate_artifacts
        + retention.candidate_orphans;
    Check {
        id: "certify.retention",
        status: if pending || eligible > 0 {
            CheckStatus::Warn
        } else {
            CheckStatus::Pass
        },
        detail: if let Some(digest) = &retention.pending_recovery_digest {
            format!(
                "confirmed GC recovery is pending; resume with `aethyme broker gc apply --confirm {digest}`"
            )
        } else {
            format!(
                "{} eligible rows, {} files, {} worktrees, {} artifacts, {} orphans; {} reclaimable bytes; {} protected findings",
                retention.candidate_rows,
                retention.candidate_files,
                retention.candidate_worktrees,
                retention.candidate_artifacts,
                retention.candidate_orphans,
                retention.estimated_reclaimable_bytes,
                retention.blockers,
            )
        },
    }
}
