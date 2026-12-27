//! Refusing to run an untrusted policy.

use super::*;

/// How an enforcement check was satisfied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrustDecision {
    NoCommands,
    Trusted,
    Grandfathered,
    TestEscape,
}

/// Refuse unless `policy` is trusted for the repository at `main_root`.
///
/// `store` is the repository's broker database when one exists; it is the
/// grandfathering evidence and receives the grandfathering event.
pub(crate) fn require_trusted(
    main_root: &Path,
    policy: &GatePolicy,
    store: Option<&mut BrokerStore>,
    session_id: Option<i64>,
) -> Result<TrustDecision, BrokerOpError> {
    if !policy.runs_commands() {
        return Ok(TrustDecision::NoCommands);
    }
    let path = record_path(main_root)?;
    require_trusted_at_path(main_root, policy, store, session_id, &path)
}

/// Enforce trust using the host-state root captured by a Broker.
///
/// A captured absence is not permission to follow a later ambient HOME/XDG
/// value. Policies without commands need no trust storage.
pub(crate) fn require_trusted_for_host_state(
    main_root: &Path,
    host_state_dir: Option<&Path>,
    policy: &GatePolicy,
    store: Option<&mut BrokerStore>,
    session_id: Option<i64>,
) -> Result<TrustDecision, BrokerOpError> {
    if !policy.runs_commands() {
        return Ok(TrustDecision::NoCommands);
    }
    let host_state_dir = host_state_dir.ok_or_else(|| BrokerOpError::InvalidStorageContext {
        reason: "captured host state directory is unavailable for gate trust".into(),
    })?;
    let path = record_path_for_host_state(main_root, host_state_dir)?;
    require_trusted_at_path(main_root, policy, store, session_id, &path)
}

fn require_trusted_at_path(
    main_root: &Path,
    policy: &GatePolicy,
    store: Option<&mut BrokerStore>,
    session_id: Option<i64>,
    path: &Path,
) -> Result<TrustDecision, BrokerOpError> {
    let decision = assess_trusted_at_path(main_root, policy, store.as_deref(), path)?;
    if decision == TrustDecision::Grandfathered
        && let Some(store) = store
    {
        // The accepted history predates this check. Record all current policy
        // digests at the same selected trust-record path.
        let mut digests = vec![policy.policy_sha256.clone()];
        digests.extend(current_policy_digests(main_root));
        digests.dedup();
        let refs = digests.iter().map(String::as_str).collect::<Vec<_>>();
        record_trust_at_path(main_root, path, &refs, "grandfathered")?;
        for digest in &digests {
            store.append_event(
                crate::events::GATE_POLICY_TRUST_GRANDFATHERED,
                session_id,
                Some(&crate::events::gate_policy_trust_payload(
                    digest,
                    "grandfathered",
                )),
            )?;
        }
    }
    Ok(decision)
}

/// Standalone trust check for callers without an open Broker, such as hooks
/// and the gate doctor. It opens the database only if it already exists.
pub(crate) fn require_trusted_standalone(
    main_root: &Path,
    policy: &GatePolicy,
) -> Result<TrustDecision, BrokerOpError> {
    if !policy.runs_commands() {
        return Ok(TrustDecision::NoCommands);
    }
    let mut store = BrokerStore::open_current_in_repo(main_root).ok().flatten();
    require_trusted(main_root, policy, store.as_mut(), None)
}
