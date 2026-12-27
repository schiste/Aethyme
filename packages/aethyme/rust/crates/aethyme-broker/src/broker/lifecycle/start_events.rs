//! Telemetry and events recorded while a session starts.

use super::*;

pub(super) fn timed_start_phase<T>(
    phases: &mut std::collections::BTreeMap<String, u64>,
    name: &'static str,
    run: impl FnOnce() -> T,
) -> T {
    let started = std::time::Instant::now();
    let result = run();
    phases.insert(
        name.into(),
        u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    );
    result
}

pub(super) fn record_workspace_create_event(
    store: &mut crate::BrokerStore,
    repository_root: &Path,
    worktree: &GitRepo,
    session_id: i64,
    base_target_sha: &str,
    duration_ms: u64,
) {
    let colocated_jj = worktree.root().join(".jj").exists();
    let (jj_change_id, jj_change_id_error) = if colocated_jj {
        // Registration only needs the ID that workspace add assigned. Avoid
        // asking JJ to snapshot every file in the just-created checkout.
        let _span = crate::phase_telemetry::span("jj_workspace_change_id");
        match crate::vcs::run_jj(
            worktree.root(),
            &[
                "--ignore-working-copy",
                "log",
                "-r",
                "@",
                "--no-graph",
                "-T",
                "change_id",
            ],
        ) {
            Ok(change_id) if !change_id.trim().is_empty() => {
                (Some(change_id.trim().to_owned()), None)
            }
            Ok(_) => (None, Some("JJ returned an empty change id".to_owned())),
            Err(error) => (None, Some(error)),
        }
    } else {
        (None, None)
    };
    let mut event = crate::audit::NewBrokerEvent::new(
        crate::audit::BrokerStage::WorkspaceCreate,
        if jj_change_id_error.is_some() {
            crate::audit::BrokerOutcome::Error
        } else {
            crate::audit::BrokerOutcome::Ok
        },
        i64::try_from(duration_ms).unwrap_or(i64::MAX),
    );
    event.session_id = Some(session_id);
    event.jj_change_id = jj_change_id;
    event.base_target_sha = Some(base_target_sha.to_string());
    event.head_commit_sha = worktree.head_commit().ok();
    event.metadata = serde_json::json!({
        "vcs_backend": if colocated_jj { "jj_colocated" } else { "git_only" },
        "workspace_slug": worktree.root().file_name().and_then(|name| name.to_str()),
        "jj_change_id_error": jj_change_id_error,
    });
    crate::warn_unrecorded(
        "record workspace creation telemetry",
        store.record_broker_event(repository_root, event),
    );
}

pub(super) fn record_agent_execution_event(
    store: &mut crate::BrokerStore,
    repository_root: &Path,
    worktree: &GitRepo,
    telemetry: AgentExecutionTelemetry<'_>,
) {
    let mut event = crate::audit::NewBrokerEvent::new(
        crate::audit::BrokerStage::AgentExec,
        telemetry.outcome,
        i64::try_from(telemetry.duration_ms).unwrap_or(i64::MAX),
    );
    event.session_id = Some(telemetry.session_id);
    event.base_target_sha = Some(telemetry.base_target_sha.to_owned());
    event.head_commit_sha = worktree.head_commit().ok();
    event.metadata = serde_json::json!({"pid": telemetry.pid});
    crate::warn_unrecorded(
        "record agent execution telemetry",
        store.record_broker_event(repository_root, event),
    );
}

pub(super) fn capture_spawned_worktree_instance_witness(
    worktree: &crate::git::GitRepo,
) -> Option<crate::events::SpawnedWorktreeInstanceWitness> {
    // Initialization returns only after the marker is synced and read back.
    // If the filesystem cannot persist it, leave this session ineligible for
    // unattended cleanup while allowing normal worktree use and finish.
    let initialized_generation = crate::root_generation::initialize(worktree.root())?;
    let witness = worktree.spawned_worktree_instance_witness()?;
    (witness.root_generation_sha256.as_deref() == Some(initialized_generation.as_str()))
        .then_some(witness)
}
