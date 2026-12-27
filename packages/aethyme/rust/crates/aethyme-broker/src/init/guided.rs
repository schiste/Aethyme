//! The guided `aethyme init` pass.

use super::*;

impl GuidedInitReport {
    pub fn certified(&self) -> bool {
        self.certify.certified()
            && self.scaffold.as_ref().is_none_or(InitReport::certified)
            && self.gates.as_ref().is_none_or(InitReport::certified)
            && self.prepare.as_ref().is_none_or(InitReport::certified)
    }
}

/// `aethyme init` — one guided pass over the whole setup: certify
/// (read-only), then scaffold (deterministic, only-if-missing writes),
/// then gate drafting and preparation drafting (adaptive, each only when
/// its file does not exist yet). Pure composition of the phases above —
/// init adds no setup logic of its own, which is what makes a second run a
/// no-op.
pub fn guided_init(repo_hint: &Path) -> Result<GuidedInitReport, BrokerOpError> {
    let certify = certify(repo_hint)?;
    if !certify.certified() {
        return Ok(GuidedInitReport {
            certify,
            scaffold: None,
            gates: None,
            prepare: None,
            changed: false,
            readiness: crate::inspect_repository_readiness(repo_hint),
        });
    }
    let repo = crate::GitRepo::discover(repo_hint).map_err(BrokerOpError::Git)?;
    let main_root = repo.main_root()?;
    let had_gates =
        aethyme_config::config_exists(&main_root.join(aethyme_config::CONFIG_DIR), "gates");
    let had_prepare =
        aethyme_config::config_exists(&main_root.join(aethyme_config::CONFIG_DIR), "prepare");
    let scaffold = scaffold(repo_hint)?;
    let gates = if had_gates {
        None
    } else {
        Some(draft_gates(repo_hint)?)
    };
    let prepare = if had_prepare {
        None
    } else {
        Some(draft_prepare(repo_hint)?)
    };
    let changed = scaffold
        .checks
        .iter()
        .chain(gates.iter().flat_map(|report| report.checks.iter()))
        .chain(prepare.iter().flat_map(|report| report.checks.iter()))
        .any(|check| check.status == CheckStatus::Created);
    Ok(GuidedInitReport {
        certify,
        scaffold: Some(scaffold),
        gates,
        prepare,
        changed,
        readiness: crate::inspect_repository_readiness(repo_hint),
    })
}
