//! Writing the drafted preparation file.

use super::*;

/// Adaptive preparation drafting: sniff the repo's manifests and write a
/// draft `.aethyme/prepare.toml`. Never overwrites, exactly like
/// [`draft_gates`]. NOT scaffolding, NOT certification — the output depends
/// on the repo.
pub fn draft_prepare(repo_hint: &Path) -> Result<InitReport, BrokerOpError> {
    let repo = crate::GitRepo::discover(repo_hint).map_err(BrokerOpError::Git)?;
    let checkout_root = repo.root();
    let check = match draft_prepare_config(checkout_root) {
        Some(draft) => ensure_file(
            &checkout_root.join(".aethyme/prepare.toml"),
            "prepare.draft",
            || draft,
        ),
        None if aethyme_config::config_exists(
            &checkout_root.join(aethyme_config::CONFIG_DIR),
            "prepare",
        ) =>
        {
            Check {
                id: "prepare.draft",
                status: CheckStatus::Pass,
                detail: ".aethyme/prepare.toml present (never overwritten)".into(),
            }
        }
        None if detects_any_manifest(checkout_root) => {
            let guidance = prepare_guidance(checkout_root);
            Check {
                id: "prepare.draft",
                status: CheckStatus::Pass,
                detail: if guidance.is_empty() {
                    "no per-worktree dependency tree — this repository's dependencies are \
                     already host-global, so a bare worktree satisfies its gates"
                        .into()
                } else {
                    format!("no step drafted — {}", guidance.join(" "))
                },
            }
        }
        None => Check {
            id: "prepare.draft",
            status: CheckStatus::Warn,
            detail: "no dependency manifest recognized at the repository root; declare \
                     .aethyme/prepare.toml yourself if this project installs anything \
                     into the worktree"
                .into(),
        },
    };
    Ok(InitReport {
        check_mode: false,
        checks: vec![check],
    })
}
