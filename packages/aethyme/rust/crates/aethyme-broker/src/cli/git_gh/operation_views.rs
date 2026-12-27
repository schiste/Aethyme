//! One coordinated operation, as text.

use super::*;

pub(in super::super) fn render_operation_show(report: &crate::OperationShowReport) {
    let operation = &report.operation;
    out!("Operation:      {}", operation.id);
    out!("Session:        {}", operation.session_id);
    out!("Provider:       {}", operation.provider.as_str());
    out!("Repository:     {}", operation.repository);
    out!("Scope:          {}", operation.scope);
    out!("Effect:         {}", operation.effect.as_str());
    out!("Status:         {}", operation.status.as_str());
    if operation.status == crate::OperationStatus::Running {
        out!(
            "Liveness:       {}",
            crate::operations::operation_liveness_summary(operation)
        );
    }
    if let Some(waiting) = coordination_wait_summary(operation) {
        out!("Queue wait:     {waiting}");
    }
    out!("Identity:       {}", operation.identity_provenance.as_str());
    if let Some(provenance) = &operation.agent_provenance {
        let program = |key: &str| {
            provenance
                .get(key)
                .and_then(|process| process.get("program"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unidentified")
                .to_string()
        };
        out!(
            "Provenance:     caller {}, holder {}, agent {}",
            program("caller"),
            program("holder"),
            provenance
                .get("session_agent_identity")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("-")
        );
    }
    out!("Command:        {}", operation.command_json);
    out!(
        "Host operation: {}",
        operation.host_operation_id.as_deref().unwrap_or("none")
    );
    out!("Reconciliation: {}", report.reconciliation.state.as_str());
    out!(
        "Write blocked:  {}",
        if report.reconciliation.write_blocked {
            "yes"
        } else {
            "no"
        }
    );
    out!("Automatic retry: forbidden");
    if report.outcome_journal == "pending" {
        out!(
            "Outcome journal: pending (the child finished; its journaled outcome is recorded \
             automatically by the next writable broker command)"
        );
    }
    if let Some(evidence) = &report.reconciliation.evidence {
        out!("Evidence:       {evidence}");
    }
    if let Some(inspection) = &report.reconciliation.remote_inspection {
        out!("Remote inspection: {inspection}");
    }
    if let Some(source) = &report.reconciliation.source {
        out!("Outcome source:   {source}");
    }
    if let Some(reason) = &report.reconciliation.operator_reason {
        out!("Operator reason: {reason}");
    }
    if let Some(recovery) = &report.reconciliation.recovery {
        out!("Inspect:        {}", recovery.inspection);
        out!("If succeeded:   {}", recovery.succeeded_command);
        out!("If failed:      {}", recovery.failed_command);
        out!("Blind retry is forbidden until reconciliation is recorded.");
    }
}

pub(in super::super) fn render_coordinated_operation(
    report: &crate::CoordinatedOperationReport,
    session_worktree: Option<&str>,
    json: bool,
) -> Result<(), UsageError> {
    if json {
        out!("{}", serde_json::to_string_pretty(report)?);
    } else {
        if !report.stdout.is_empty() {
            print!("{}", report.stdout);
            if !report.stdout.ends_with('\n') {
                out!();
            }
        }
        if !report.stderr.is_empty() {
            eprint!("{}", report.stderr);
            if !report.stderr.ends_with('\n') {
                eprintln!();
            }
        }
        if report.stdout_truncated {
            eprintln!(
                "provider stdout exceeded the broker capture limit; displayed output is incomplete"
            );
        }
        if report.stderr_truncated {
            eprintln!(
                "provider stderr exceeded the broker capture limit; displayed output is incomplete"
            );
        }
        out!(
            "operation {}: {} {} on {} ({} effect)",
            report.operation.id,
            report.operation.provider.as_str(),
            report.operation.status.as_str(),
            report.operation.repository,
            report.classification,
        );
        // Session ids are numbered per repository and resolved against the
        // broker of the caller's directory, so naming the worktree the id
        // resolved to is what makes a session of the wrong repository visible
        // at the point of the command rather than later from its effects.
        if let Some(worktree) = session_worktree {
            out!(
                "  session {} worktree: {worktree}",
                report.operation.session_id
            );
        }
        // What the push actually sent. The planner resolved this before the
        // command ran; printing it is what makes a refspec that resolved to an
        // unintended commit visible at the point of the push rather than later
        // from CI metadata (#269).
        for pushed in &report.pushed_refs {
            out!(
                "  pushed {} -> {}",
                &pushed.proposed_sha[..pushed.proposed_sha.len().min(12)],
                pushed.destination_ref,
            );
        }
        // A create that exited non-zero has already been reconciled against the
        // repository by now, so the operator reads the answer here rather than
        // going to look for the issue by hand (#184).
        if let Some(outcome) = report.create_outcome() {
            out!("{outcome}");
        }
        // The PR is linkable the moment it exists; starting the watch is left
        // to the caller because it polls the provider, and this command may
        // still be inside the repository write lock (#150, and #138 for why).
        if let Some(cleanup) = &report.post_merge_cleanup {
            out!(
                "post-merge integration cleanup: {} — {}",
                cleanup.state.as_str(),
                cleanup.explanation
            );
            if let Some(operation_id) = cleanup.fetch_operation_id {
                out!("  upstream refresh operation: {operation_id}");
            }
            if let Some(command) = &cleanup.next_action {
                out!("  next: {command}");
            }
        }
    }
    Ok(())
}

pub(super) fn render_host_operation_show(operation: &crate::HostOperation) {
    out!("Host operation: {}", operation.operation_id);
    out!("Provider:       {}", operation.provider.as_str());
    out!("Remote:         {}", operation.remote_key);
    out!("Effect:         {}", operation.effect.as_str());
    out!("Status:         {}", operation.status.as_str());
    out!("Holder PID:     {}", operation.holder_pid);
    out!("Created at:     {}", operation.created_at);
    out!("Updated at:     {}", operation.updated_at);
    if let Some(finished_at) = operation.finished_at {
        out!("Finished at:    {finished_at}");
    }
}
