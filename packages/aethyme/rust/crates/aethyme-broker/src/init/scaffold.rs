//! Writing the broker scaffolding.

use super::*;

/// Fixed broker scaffolding plus a managed README learning section.
/// Config, ignore rules and database schema are repository-independent;
/// README updates preserve repository prose outside the owned section.
/// Adaptive generation (gates drafting, docs, charts) lives elsewhere.
pub fn scaffold(repo_hint: &Path) -> Result<InitReport, BrokerOpError> {
    let mut checks = Vec::new();
    let repo = crate::GitRepo::discover(repo_hint).map_err(BrokerOpError::Git)?;
    let checkout_root = repo.root().to_path_buf();
    let main_root = repo.main_root()?;

    checks.push(ensure_file(
        &checkout_root.join(".aethyme/config.toml"),
        "scaffold.config-toml",
        || CONFIG_TEMPLATE.to_string(),
    ));
    checks.push(ensure_file(
        &repo.git_common_dir()?.join(ACTIVATION_MARKER_RELPATH),
        "scaffold.shared-activation",
        || ACTIVATION_MARKER_CONTENT.to_string(),
    ));
    checks.push(ensure_gitignore_block(&checkout_root));
    checks.push(
        match aethyme_enhance::readme::ensure_guidance(&checkout_root) {
            Ok(action) => Check {
                id: "scaffold.readme-skills",
                status: if action.action == "unchanged" {
                    CheckStatus::Pass
                } else {
                    CheckStatus::Created
                },
                detail: format!(
                    "{}: {} skill-learning guidance; existing prose preserved",
                    action.relative_path, action.action
                ),
            },
            Err(detail) => Check {
                id: "scaffold.readme-skills",
                status: CheckStatus::Fail,
                detail,
            },
        },
    );

    let db_existed = main_root.join(crate::BROKER_DB_RELPATH).exists();
    let store = crate::BrokerStore::open_in_repo(&main_root)?;
    let integrity = store.integrity_check()?;
    checks.push(Check {
        id: "scaffold.broker-db",
        status: if integrity != "ok" {
            CheckStatus::Fail
        } else if db_existed {
            CheckStatus::Pass
        } else {
            CheckStatus::Created
        },
        detail: format!("integrity: {integrity}"),
    });

    Ok(InitReport {
        check_mode: false,
        checks,
    })
}

/// Checkout-local scaffolding for an opt-in Aethyme activation.
///
/// This intentionally omits the tracked `.gitignore` contract. The caller
/// owns local Git exclusions, while broker configuration, gate drafts, and
/// the database retain their ordinary repository-relative locations so the
/// rest of the broker needs no local-mode branches.
pub fn scaffold_local(repo_hint: &Path) -> Result<InitReport, BrokerOpError> {
    let mut checks = Vec::new();
    let repo = crate::GitRepo::discover(repo_hint).map_err(BrokerOpError::Git)?;
    let checkout_root = repo.root().to_path_buf();
    let main_root = repo.main_root()?;

    checks.push(ensure_file(
        &checkout_root.join(".aethyme/config.toml"),
        "scaffold-local.config-toml",
        || CONFIG_TEMPLATE.to_string(),
    ));
    checks.push(ensure_file(
        &repo.git_common_dir()?.join(ACTIVATION_MARKER_RELPATH),
        "scaffold-local.shared-activation",
        || ACTIVATION_MARKER_CONTENT.to_string(),
    ));

    let db_existed = main_root.join(crate::BROKER_DB_RELPATH).exists();
    let store = crate::BrokerStore::open_in_repo(&main_root)?;
    let integrity = store.integrity_check()?;
    checks.push(Check {
        id: "scaffold-local.broker-db",
        status: if integrity != "ok" {
            CheckStatus::Fail
        } else if db_existed {
            CheckStatus::Pass
        } else {
            CheckStatus::Created
        },
        detail: format!("integrity: {integrity}"),
    });

    Ok(InitReport {
        check_mode: false,
        checks,
    })
}

/// Adaptive gate drafting (`aethyme broker advanced gates draft`): sniff the
/// repo's manifests and write a draft gates.toml. Never overwrites.
/// NOT scaffolding, NOT certification — output depends on the repo.
pub fn draft_gates(repo_hint: &Path) -> Result<InitReport, BrokerOpError> {
    let repo = crate::GitRepo::discover(repo_hint).map_err(BrokerOpError::Git)?;
    let checkout_root = repo.root();
    let check = match draft_gate_config(checkout_root) {
        Some(draft) => ensure_file(
            &checkout_root.join(".aethyme/gates.toml"),
            "gates.draft",
            || draft,
        ),
        None if aethyme_config::config_exists(
            &checkout_root.join(aethyme_config::CONFIG_DIR),
            "gates",
        ) =>
        {
            Check {
                id: "gates.draft",
                status: CheckStatus::Pass,
                detail: ".aethyme/gates.toml present (never overwritten)".into(),
            }
        }
        None => Check {
            id: "gates.draft",
            status: CheckStatus::Warn,
            detail: "no manifests recognized — define .aethyme/gates.toml yourself; \
                     until then the broker runs conflict-only (no verification)"
                .into(),
        },
    };
    Ok(InitReport {
        check_mode: false,
        checks: vec![check],
    })
}
