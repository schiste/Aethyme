use super::*;

pub(in crate::merge) fn begin(store: &crate::BrokerStore) -> Result<(i64, i64), BrokerOpError> {
    let floor = store
        .connection()
        .query_row("SELECT COALESCE(MAX(id),0) FROM gate_results", [], |row| {
            row.get(0)
        })
        .map_err(crate::BrokerError::from)?;
    Ok((crate::clock::epoch_ms(), floor))
}

pub(super) fn class(name: &str) -> Option<&'static str> {
    ["deterministic", "threshold", "rubric"]
        .into_iter()
        .find(|class| name.starts_with(&format!("knowledge-{class}-")))
}

pub(super) fn recorded(
    store: &crate::BrokerStore,
    id: i64,
    session: i64,
    run: &GateRunOutcome,
    profile: Option<&str>,
    started: i64,
    now: i64,
) -> Result<bool, BrokerOpError> {
    Ok(store
        .connection()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM gate_results
            WHERE id=?1 AND session_id=?2 AND gate_name=?3 AND tree_hash=?4
            AND definition_hash=?5 AND execution_profile_hash IS ?6
            AND status='pass' AND exit_code=0 AND cleared_at IS NULL
            AND created_at>=?7 AND created_at<=?8)",
            rusqlite::params![
                id,
                session,
                run.gate,
                run.tree_hash,
                run.definition_hash,
                profile,
                started,
                now
            ],
            |row| row.get(0),
        )
        .map_err(crate::BrokerError::from)?)
}

pub(super) fn judge(
    run: &GateRunOutcome,
    tree: &str,
    declared: bool,
    fresh: bool,
    kind: &str,
) -> &'static str {
    if run.tree_hash != tree || !declared {
        return "mismatch";
    }
    if run.status == crate::GateStatus::Fail {
        return "failed";
    }
    if run.status != crate::GateStatus::Pass
        || run.is_host_fault()
        || run.cached
        || !fresh
        || run.run_id.is_none()
        || run.exit_code != Some(0)
        || run
            .cache_provenance
            .as_ref()
            .and_then(|p| p.execution_profile_digest.as_deref())
            .is_none_or(str::is_empty)
    {
        return "inconclusive";
    }
    if kind == "rubric" {
        return "review_required";
    }
    "pass"
}

/// Count the owner's typed approvals recorded on this host.
pub(super) fn written(
    repo: &GitRepo,
    base: &store::Snapshot,
    tree: &store::Snapshot,
    context: &mut policy::Context,
) -> Result<(), BrokerOpError> {
    let _span = crate::phase_telemetry::span("knowledge_written_approvals");
    let common = repo.git_common_dir()?;
    let ids = aethyme_engine::knowledge_service::written::approved(&common, base, tree).map_err(
        |_| BrokerOpError::GraphImpactInvalid {
            reason: "unreadable knowledge approvals".into(),
        },
    )?;
    context.human_authorities.insert("owner".into());
    for id in ids {
        context
            .approvals
            .insert((context.subject.clone(), id, "owner".into()));
    }
    Ok(())
}
