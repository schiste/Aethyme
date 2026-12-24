//! Probing gate quality.

use super::*;

/// Run all gates, or one explicitly selected gate, in a disposable detached
/// worktree at exact committed HEAD. Result/cache rows live in a temporary
/// broker-owned database, so the repository's normal gate cache is neither
/// read nor populated. Logs and live-use coordination use the primary
/// repository's normal gate runtime namespace.
pub fn probe_gate_quality(
    repo: &crate::GitRepo,
    only: Option<&str>,
    progress: &dyn crate::GateProgressSink,
) -> Result<GateDoctorReport, GateDoctorError> {
    let mut report = inspect_gate_quality(repo)?;
    let head = report.source_head.clone();
    let (_, gates) = crate::load_gates_at_commit(repo, &head)
        .map_err(|error| GateDoctorError::Probe(error.to_string()))?;
    if let Some(name) = only
        && !gates.iter().any(|gate| gate.name == name)
    {
        return Err(GateDoctorError::Probe(format!(
            "no configured gate named {name:?}"
        )));
    }
    let selected_gates = gates
        .iter()
        .filter(|gate| only.is_none_or(|name| gate.name == name))
        .map(|gate| gate.name.clone())
        .collect::<Vec<_>>();

    let main_root = repo.main_root()?;
    // A probe runs the committed gates for real, so it needs the same trust
    // as any other run of repository-defined commands.
    crate::broker::gate_trust::policy_at_commit(repo, &head)
        .and_then(|policy| {
            crate::broker::gate_trust::require_trusted_standalone(&main_root, &policy)
        })
        .map_err(|error| GateDoctorError::Probe(error.to_string()))?;
    let worktree_root_plan = crate::verification::default_worktree_root_plan(&main_root);
    let mut slot = crate::verification::ExactTreeVerificationSlot::acquire_with_worktree_root_plan(
        &main_root,
        "gate-doctor-probe",
        &worktree_root_plan,
    )
    .map_err(|error| GateDoctorError::Probe(error.to_string()))?;
    let checkout = slot
        .materialize(repo, &head)
        .map_err(|error| GateDoctorError::Probe(error.to_string()))?;
    let before = capture_probe_state(checkout.root())?;
    let runtime = tempfile::tempdir().map_err(|error| GateDoctorError::Probe(error.to_string()))?;
    let mut store = crate::BrokerStore::open(&runtime.path().join("probe.db"))
        .map_err(|error| GateDoctorError::Probe(error.to_string()))?;
    // Gate coordination uses the real repository lifecycle and artifact-use
    // namespace. Only result/cache storage is disposable; substituting the
    // temporary database directory for the repository loses that identity.
    let outcomes = if let Some(name) = only {
        crate::gates::run_named(
            &mut store,
            &main_root,
            &checkout,
            &gates,
            &[],
            name,
            None,
            crate::CachePolicy::Bypass,
        )
    } else {
        crate::gates::run_all_with_progress(
            &mut store,
            &main_root,
            &checkout,
            &gates,
            None,
            crate::CachePolicy::Bypass,
            progress,
        )
    }
    .map_err(|error| GateDoctorError::Probe(error.to_string()))?;
    let after = capture_probe_state(checkout.root())?;
    let mutations = after.difference(&before);
    add_probe_mutation_findings(&mut report.findings, &mutations);
    sort_findings(&mut report.findings);
    let outcomes = outcomes
        .into_iter()
        .map(|outcome| GateProbeOutcome {
            gate: outcome.gate,
            status: outcome.status,
            failure_class: outcome.failure_class,
            exit_code: outcome.exit_code,
            duration_ms: outcome.duration_ms,
            definition_hash: outcome.definition_hash,
            acquired_declared_resources: outcome.resource_lease.is_some(),
        })
        .collect::<Vec<_>>();
    let passed = outcomes
        .iter()
        .all(|outcome| outcome.status == crate::GateStatus::Pass);
    report.probe = Some(GateProbeReport {
        schema_version: 1,
        selected_gates,
        worktree: GateProbeWorktree {
            exact_head: head,
            detached: true,
            clean_before: before.is_clean(),
            configuration_source: "committed_head".into(),
            result_cache: "ephemeral_probe_only".into(),
            dependency_preparation: "not_run".into(),
        },
        outcomes,
        mutations,
        passed,
    });
    Ok(report)
}
