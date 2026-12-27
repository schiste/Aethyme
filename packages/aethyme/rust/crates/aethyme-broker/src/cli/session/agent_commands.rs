//! `broker start-agent`, `agents` and `owners`.

use super::*;

/// `broker start-agent`.
pub(in super::super) fn run_start_agent(parsed: Parsed) -> Result<(), UsageError> {
    let command_started = std::time::Instant::now();
    Broker::reject_integration_based_review_task(parsed.pull_request)?;
    let context = session_context(&parsed)?;
    let task = parsed
        .task
        .ok_or(UsageError::Message("start-agent requires --task".into()))?;
    let cmd = parsed
        .cmd
        .ok_or(UsageError::Message("start-agent requires --cmd".into()))?;
    let open_started = std::time::Instant::now();
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    warn_stale_broker_binary(&broker);
    let agent_identity = session_agent_identity(parsed.agent.as_deref());
    let open_ms = u64::try_from(open_started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let allocation_started = std::time::Instant::now();
    let allocation = broker.start_agent_report_with_context_timed(
        &task,
        &cmd,
        agent_identity.as_deref(),
        context,
        parsed.base.as_deref(),
    );
    let allocation_ms = u64::try_from(allocation_started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let crate::broker::TimedStartReport {
        report,
        mut phase_timings_ms,
    } = match allocation {
        Ok(report) => report,
        Err(error) => {
            telemetry::set_command_metric_details(
                serde_json::json!({"phase_timings_ms": {"broker_open": open_ms, "session_allocation": allocation_ms}}),
            );
            return Err(error.into());
        }
    };
    phase_timings_ms.insert("broker_open".into(), open_ms);
    phase_timings_ms.insert("session_allocation".into(), allocation_ms);
    telemetry::set_metric_session(report.session.id);
    let response_started = std::time::Instant::now();
    let tab_rename = crate::chau7_mcp::rename_session_tab(
        &report.session,
        None,
        broker
            .main_root()
            .file_name()
            .and_then(|name| name.to_str()),
    );
    let session = &report.session;
    if parsed.json {
        let duplicates = broker.duplicate_work_for(session);
        record_start_response_timings(&mut phase_timings_ms, command_started, response_started);
        out!(
            "{}",
            session_action_json(
                &report,
                &tab_rename,
                None,
                &duplicates,
                None,
                None,
                Some(&phase_timings_ms),
                None,
            )?
        );
    } else {
        record_start_response_timings(&mut phase_timings_ms, command_started, response_started);
        let render_started = std::time::Instant::now();
        out!(
            "Started session {} (pid {}) — worktree {} on branch {}\nLog: {}",
            session.id,
            session.pid.unwrap_or(-1),
            session.worktree_path,
            session.branch,
            session.log_path.as_deref().unwrap_or("-"),
        );
        render_tab_rename(&tab_rename);
        render_start_base(&report.start_base);
        render_worktree_placement(&report.worktree_placement);
        render_duplicate_work(session.id, &broker.duplicate_work_for(session));
        record_start_render_timings(&mut phase_timings_ms, render_started);
        out!(
            "Startup phase timings (ms): {}",
            serde_json::to_string(&phase_timings_ms)?
        );
    }
    Ok(())
}

/// `broker agents`.
pub(in super::super) fn run_agents(parsed: Parsed) -> Result<(), UsageError> {
    // A report, never a decision: it may reuse changed-path answers.
    crate::worktree_watch::allow_reuse_for_this_command();
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let (overlaps, views) = if parsed.read_only_snapshot {
        (
            broker.lease_overlaps_snapshot()?,
            broker.agents_snapshot(now_ms())?,
        )
    } else {
        (broker.refresh_leases()?, broker.agents(now_ms())?)
    };
    let overlap_pairs = broker.overlap_pairs_snapshot(&overlaps);
    if parsed.json {
        out!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "agents": views,
                "overlaps": overlaps,
                "overlap_pairs": overlap_pairs,
            }))?
        );
    } else if views.is_empty() {
        out!(
            "No live sessions. Start one with `aethyme broker start --task \"...\" --short-name \"<short name>\"`."
        );
    } else {
        out!(
            "{:<4} {:<8} {:<8} {:<24} TASK",
            "ID",
            "STATUS",
            "ORIGIN",
            "BRANCH"
        );
        for view in views {
            out!(
                "{:<4} {:<8} {:<8} {:<24} {}",
                view.session.id,
                view.derived_status.as_str(),
                view.session.origin.as_str(),
                view.session.branch,
                view.session.task.as_deref().unwrap_or("-"),
            );
        }
        print_overlap_warnings(&overlap_pairs);
    }
    Ok(())
}

/// `broker owners`: the sessions behind landed commits (#1238).
pub(in super::super) fn run_owners(parsed: Parsed) -> Result<(), UsageError> {
    let range = parsed
        .commits
        .clone()
        .ok_or_else(|| UsageError::Message("owners requires --commits <from>..<to>".into()))?;
    if let Some(extra) = parsed.positional.first() {
        return Err(UsageError::Message(format!(
            "owners takes no positional arguments; got {extra:?}"
        )));
    }
    let broker = open_broker(parsed.read_only_snapshot)?;
    let report = broker.owners(&range, &parsed.planned_paths, now_ms())?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    let scope = if report.paths.is_empty() {
        String::new()
    } else {
        format!(" touching {}", report.paths.join(", "))
    };
    out!(
        "{} commit(s) in {}{}{}.",
        report.commits.len(),
        report.range,
        scope,
        if report.truncated {
            format!(" (newest {} only)", crate::MAX_OWNER_COMMITS)
        } else {
            String::new()
        }
    );
    if report.owners.is_empty() {
        out!("No owning session found.");
    } else {
        out!(
            "{:<6} {:<8} {:<5} {:<6} {:<40} COMMITS",
            "ID",
            "STATUS",
            "LIVE",
            "PR",
            "BRANCH"
        );
        for owner in &report.owners {
            out!(
                "{:<6} {:<8} {:<5} {:<6} {:<40} {}",
                owner.session_id,
                owner.status.as_str(),
                if owner.live { "yes" } else { "no" },
                owner
                    .pull_request
                    .map(|number| format!("#{number}"))
                    .unwrap_or_else(|| "-".into()),
                owner.branch,
                owner
                    .commits
                    .iter()
                    .map(|sha| &sha[..sha.len().min(9)])
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        }
    }
    if !report.unowned.is_empty() {
        out!(
            "Without an owning session: {}",
            report
                .unowned
                .iter()
                .map(|sha| &sha[..sha.len().min(9)])
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
    Ok(())
}
