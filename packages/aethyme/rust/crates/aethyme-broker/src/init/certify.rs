//! The read-only certification pass.

use super::*;

/// The certification method: read-only, deterministic checks only.
pub fn certify(repo_hint: &Path) -> Result<InitReport, BrokerOpError> {
    let facts = certification_facts(repo_hint)?;
    let mut checks = facts.checks;
    let Some(repository) = facts.repository else {
        return Ok(InitReport {
            check_mode: true,
            checks,
        });
    };

    // Broker state: verified only when it exists (certification creates
    // nothing — the db appears on first adopt/scaffold use).
    let db_path = repository.main_root.join(crate::BROKER_DB_RELPATH);
    if db_path.exists() {
        let mut broker = Broker::open(&repository.main_root)?;
        let report = broker.doctor()?;
        checks.push(Check {
            id: "certify.broker-db",
            status: if report.integrity == "ok" {
                CheckStatus::Pass
            } else {
                CheckStatus::Fail
            },
            detail: format!("integrity: {}", report.integrity),
        });
        checks.push(retention_certification_check(&report.retention));
        for id in &report.missing_worktrees {
            checks.push(Check {
                id: "certify.missing-worktree",
                status: CheckStatus::Warn,
                detail: format!("session {id} worktree is missing (cleanup or re-adopt)"),
            });
        }
    } else {
        checks.push(Check {
            id: "certify.broker-db",
            status: CheckStatus::Warn,
            detail: "broker database not created yet (appears on first adopt)".into(),
        });
    }

    Ok(InitReport {
        check_mode: true,
        checks,
    })
}

pub(super) fn check_graph_enrollment(checkout_root: &Path) -> Check {
    let fragments_present = checkout_root.join(".aethyme/graph").is_dir();
    match crate::GraphIntegrityPolicy::load(checkout_root) {
        Ok(policy) if policy.enforces_committed_fragments() && fragments_present => Check {
            id: "certify.graph",
            status: CheckStatus::Pass,
            detail: "authoritative graph fragments are present; use `aethyme graph status --repo .` for exact-tree freshness"
                .into(),
        },
        Ok(policy) if policy.enforces_committed_fragments() => Check {
            id: "certify.graph",
            status: CheckStatus::Warn,
            detail: "graph authority is enabled but fragments are not committed; commit enrollment, then review `aethyme graph refresh plan --repo . --diff`"
                .into(),
        },
        Ok(_) if fragments_present => Check {
            id: "certify.graph",
            status: CheckStatus::Warn,
            detail: "graph fragments exist while graph authority is disabled; review repository policy before relying on them"
                .into(),
        },
        Ok(_) => Check {
            id: "certify.graph",
            status: CheckStatus::Skipped,
            detail: "graph authority disabled (optional); default deployment performs no graph generation"
                .into(),
        },
        Err(error) => Check {
            id: "certify.graph",
            status: CheckStatus::Fail,
            detail: format!("invalid graph policy: {error}"),
        },
    }
}

pub(super) fn check_retention_policy(main_root: &Path) -> Check {
    match crate::load_retention_policy(main_root) {
        Ok(policy) => Check {
            id: "certify.retention-policy",
            status: CheckStatus::Pass,
            detail: format!(
                "retention schema {} valid; startup recovery budget {}ms",
                policy.schema_version, policy.startup_budget_ms
            ),
        },
        Err(error) => Check {
            id: "certify.retention-policy",
            status: CheckStatus::Fail,
            detail: error.to_string(),
        },
    }
}
