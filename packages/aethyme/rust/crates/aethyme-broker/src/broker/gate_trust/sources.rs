//! Reading the policy from a checkout or a commit.

use super::*;

/// The policy a checkout's files declare.
pub(crate) fn policy_at_root(root: &Path) -> Result<GatePolicy, BrokerOpError> {
    let gates = match crate::gates::load_gates(root) {
        Ok(gates) => gates,
        Err(GateConfigError::Missing(_)) => Vec::new(),
        Err(error) => return Err(error.into()),
    };
    let prepare = crate::preparation::load_config(root)?;
    Ok(GatePolicy::from_parts(&gates, prepare.as_ref()))
}

/// The policy as committed at `commit`.
pub(crate) fn policy_at_commit(repo: &GitRepo, commit: &str) -> Result<GatePolicy, BrokerOpError> {
    let gates = match repo.config_toml_at_commit(commit, "gates")? {
        Some(text) => crate::gates::parse_gates(&text)?,
        None => Vec::new(),
    };
    let prepare = repo
        .config_toml_at_commit(commit, "prepare")?
        .map(|text| crate::preparation::parse_config(&text))
        .transpose()?;
    Ok(GatePolicy::from_parts(&gates, prepare.as_ref()))
}

/// The policy committed at the integration branch tip, when there is one.
pub(crate) fn integration_tip_policy(main_root: &Path) -> Option<GatePolicy> {
    let repo = GitRepo::discover(main_root).ok()?;
    let branch = crate::PromoteConfig::load(main_root).branch;
    let tip = repo.resolve_ref(&format!("refs/heads/{branch}"))?;
    policy_at_commit(&repo, &tip).ok()
}

/// The distinct policies that would run for this repository: the checkout's
/// files and, when it differs, what is committed at the integration tip --
/// the base that judges the next submission.
pub(super) fn policy_sources(
    main_root: &Path,
    checkout_root: &Path,
    trusted: &[TrustedPolicy],
) -> Result<Vec<PolicySource>, BrokerOpError> {
    let mut sources = vec![("checkout", policy_at_root(checkout_root)?)];
    if let Some(tip) = integration_tip_policy(main_root)
        && tip.policy_sha256 != sources[0].1.policy_sha256
    {
        sources.push(("integration_tip", tip));
    }
    Ok(sources
        .into_iter()
        .filter(|(_, policy)| policy.runs_commands())
        .map(|(source, policy)| PolicySource {
            source,
            trusted: trusted
                .iter()
                .any(|entry| entry.policy_sha256 == policy.policy_sha256),
            policy,
            units: Vec::new(),
        })
        .collect())
}
