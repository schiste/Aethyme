//! Judging a policy against the trust record without refusing.

use super::*;

/// Assess trust using the host-state root captured by a Broker.
pub(crate) fn assess_trusted_for_host_state(
    main_root: &Path,
    host_state_dir: Option<&Path>,
    policy: &GatePolicy,
    store: Option<&BrokerStore>,
) -> Result<TrustDecision, BrokerOpError> {
    if !policy.runs_commands() {
        return Ok(TrustDecision::NoCommands);
    }
    let host_state_dir = host_state_dir.ok_or_else(|| BrokerOpError::InvalidStorageContext {
        reason: "captured host state directory is unavailable for gate trust".into(),
    })?;
    let path = record_path_for_host_state(main_root, host_state_dir)?;
    assess_trusted_at_path(main_root, policy, store, &path)
}

pub(super) fn assess_trusted_at_path(
    main_root: &Path,
    policy: &GatePolicy,
    store: Option<&BrokerStore>,
    path: &Path,
) -> Result<TrustDecision, BrokerOpError> {
    let record = read_record(path)?;
    let trusted = record.as_ref().map(|r| r.trusted.as_slice()).unwrap_or(&[]);
    if trusted
        .iter()
        .any(|entry| entry.policy_sha256 == policy.policy_sha256)
    {
        return Ok(TrustDecision::Trusted);
    }
    if test_escape_enabled() {
        return Ok(TrustDecision::TestEscape);
    }
    if trusted.is_empty() && store.is_some_and(has_gate_history) {
        return Ok(TrustDecision::Grandfathered);
    }
    Err(BrokerOpError::GatePolicyUntrusted {
        repository: main_root.to_string_lossy().into_owned(),
        policy_sha256: policy.policy_sha256.clone(),
        state: if trusted.is_empty() {
            "has never been trusted on this machine"
        } else {
            "changed since it was last trusted on this machine"
        },
        trust_command: trust_command(main_root),
    })
}

/// Digests of the policies the repository declares right now: the main
/// checkout's files and the integration tip. Best effort; a source that
/// cannot be read contributes nothing.
pub(super) fn current_policy_digests(main_root: &Path) -> Vec<String> {
    let mut digests = Vec::new();
    if let Ok(policy) = policy_at_root(main_root) {
        digests.push(policy.policy_sha256);
    }
    if let Some(policy) = integration_tip_policy(main_root) {
        digests.push(policy.policy_sha256);
    }
    digests
}
