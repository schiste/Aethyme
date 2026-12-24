//! Finish, cleanup sweep and handoff as text.

use super::*;

pub(in super::super) fn render_finish_report(report: &crate::FinishReport) {
    out!(
        "Finish session {}: {}",
        report.session_id,
        report.status.as_str()
    );
    out!("  {}", report.summary);
    out!("  worktree: {}", report.worktree_path);
    if let Some(entry_id) = report.latest_queue_entry_id {
        let status = report
            .latest_queue_status
            .map(|status| status.as_str())
            .unwrap_or("unknown");
        out!("  latest queue: qid {entry_id} ({status})");
    }
    out!(
        "  delivery: submitted={}, promoted={}, published={}",
        if report.delivery.submitted {
            "yes"
        } else {
            "no"
        },
        if report.delivery.promoted {
            "yes"
        } else {
            "no"
        },
        if report.delivery.published {
            "yes"
        } else {
            "no"
        },
    );
    if !report.dirty_paths.is_empty() {
        out!("  dirty paths: {}", capped_join(&report.dirty_paths, 8));
    }
    if report.unsubmitted_commits > 0 {
        out!("  unsubmitted commits: {}", report.unsubmitted_commits);
    }
    out!(
        "  pending work: {} ({} dirty paths, {} unsubmitted commits{})",
        if report.pending_work.present {
            "yes"
        } else {
            "no"
        },
        report.pending_work.dirty_path_count,
        report.pending_work.unsubmitted_commits,
        if report.pending_work.worktree_missing {
            ", worktree missing"
        } else {
            ""
        },
    );
    if report.leases_held.is_empty() {
        out!("  leases held: none recorded");
    } else {
        // Past tense once closed: closing released these, and the list is
        // handoff history rather than a claim of current ownership (#141).
        if report.cleanup.completed {
            out!("  leases at close:");
        } else {
            out!("  leases held:");
        }
        for lease in &report.leases_held {
            out!(
                "    {} {} {} (expires {}, released {})",
                lease.kind.as_str(),
                match lease.state {
                    crate::FinishLeaseState::Active => "active",
                    crate::FinishLeaseState::Released => "released",
                    crate::FinishLeaseState::Expired => "expired",
                },
                lease.path,
                lease
                    .expires_at
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "never".into()),
                lease
                    .released_at
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "never".into()),
            );
        }
    }
    match &report.last_gate {
        Some(gate) => out!(
            "  last gate: {} {} on tree {} at {} ({})",
            gate.gate,
            gate.status.as_str(),
            short_commit(&gate.tree_hash),
            gate.recorded_at,
            match gate.cache_source {
                crate::FinishGateCacheSource::Executed => "executed",
                crate::FinishGateCacheSource::CacheHit => "cache hit",
            }
        ),
        None => out!("  last gate: none recorded"),
    }
    match &report.last_graph_integrity {
        Some(graph) => out!(
            "  last graph integrity: {} on tree {} under policy {} at {}",
            graph.status.as_str(),
            short_commit(&graph.tree_hash),
            short_commit(&graph.policy_digest),
            graph.recorded_at,
        ),
        None => out!("  last graph integrity: none recorded"),
    }
    out!(
        "  cleanup safe: {}",
        if report.cleanup_safe { "yes" } else { "no" }
    );
    out!(
        "  physical cleanup: requested={}, kept={}, attempted={}, completed={}, reclaimed={} bytes",
        report.cleanup.requested,
        report.cleanup.kept,
        report.cleanup.attempted,
        report.cleanup.completed,
        report.cleanup.reclaimed_bytes,
    );
    out!(
        "    worktree: {} ({})",
        report.worktree_path,
        if report.cleanup.worktree_removed {
            "removed"
        } else {
            "retained"
        }
    );
    if let Some(branch) = &report.cleanup.branch_ref {
        out!(
            "    branch: {}{} ({})",
            branch,
            report
                .cleanup
                .branch_tip
                .as_deref()
                .map(|tip| format!(" at {tip}"))
                .unwrap_or_default(),
            if report.cleanup.branch_removed {
                "removed"
            } else {
                "retained"
            }
        );
    }
    if let Some(action) = &report.cleanup.recovery_action {
        out!("    recovery: {action}");
    }
    for warning in &report.warnings {
        out!("  warning: {warning}");
    }
    if report.next_commands.is_empty() {
        out!("  next: none");
    } else {
        out!("  next:");
        for command in &report.next_commands {
            out!("    run: {command}");
        }
    }
    out!(
        "  recommended next: {}",
        report.recommended_next_action.as_deref().unwrap_or("none")
    );
}

pub(in super::super) fn render_cleanup_sweep_report(
    report: &crate::CleanupSweepReport,
    detail: bool,
) {
    out!(
        "Cleanup {}: {} retained broker-owned worktrees, {} eligible",
        if report.applied { "apply" } else { "plan" },
        report.plan.retained_worktree_count,
        report.plan.eligible_worktree_count,
    );
    out!(
        "  retained: {}; reclaimable now: {}; branches: {} retained, {} eligible",
        human_bytes(report.plan.estimated_retained_bytes),
        human_bytes(report.plan.estimated_reclaimable_bytes),
        report.plan.retained_branch_count,
        report.plan.eligible_branch_count,
    );
    out!("  reviewed plan digest: {}", report.plan.digest);
    if let Some(cursor) = report.plan.batch_last_session {
        out!("  next batch cursor: --after-session {cursor}");
    }
    render_capped(&report.plan.worktrees, GC_LIST_CAP, detail, |item| {
        out!(
            "  session {}: {} ({}) — {}",
            item.session_id,
            item.disposition.as_str(),
            item.estimated_bytes
                .map(human_bytes)
                .unwrap_or_else(|| "size unavailable".into()),
            item.reason,
        );
        out!("    {}", item.worktree_path);
        if let Some(branch_tip) = &item.branch_tip {
            out!("    {} at {}", item.branch_ref, branch_tip);
        }
        for command in &item.inspection_commands {
            out!("    inspect: {command}");
        }
        if !item.eligible() {
            out!("    explicit discard: {}", item.force_cleanup_command);
        }
    });
    if report.applied {
        out!(
            "  removed: {}",
            if report.removed_session_ids.is_empty() {
                "none".into()
            } else {
                report
                    .removed_session_ids
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        );
        for failure in &report.failures {
            out!(
                "  retained session {} after revalidation: {}",
                failure.session_id,
                failure.reason
            );
        }
        if report.artifact_directories_reclaimed > 0 {
            out!(
                "  build output reclaimed from kept worktrees: {} ({} director{})",
                human_bytes(report.artifact_bytes_reclaimed),
                report.artifact_directories_reclaimed,
                if report.artifact_directories_reclaimed == 1 {
                    "y"
                } else {
                    "ies"
                }
            );
        }
    } else if report.plan.eligible_worktree_count > 0 || report.plan.eligible_branch_count > 0 {
        let scope = match (report.plan.closed_before_ms, report.plan.batch_limit) {
            (Some(before), Some(limit)) => format!(
                " --closed-before-ms {before} --after-session {} --limit {limit}",
                report.plan.after_session.unwrap_or(0)
            ),
            _ => String::new(),
        };
        out!(
            "  apply: aethyme broker finish cleanup --all-cleaned{scope} --apply --confirm {}",
            report.plan.digest
        );
    }
}

pub(in super::super) fn render_handoff_report(report: &crate::SessionHandoffReport) {
    let handoff = &report.handoff;
    out!(
        "Session {} handoff: {} (event {} at {})",
        handoff.session_id,
        handoff.status.as_str(),
        report.event_id,
        report.recorded_at
    );
    if let Some(entry_id) = handoff.latest_queue_entry_id {
        let status = handoff
            .latest_queue_status
            .map(|status| status.as_str())
            .unwrap_or("unknown");
        out!("  latest queue: qid {entry_id} ({status})");
    }
    out!(
        "  delivery: submitted={}, promoted={}, published={}",
        if handoff.delivery.submitted {
            "yes"
        } else {
            "no"
        },
        if handoff.delivery.promoted {
            "yes"
        } else {
            "no"
        },
        if handoff.delivery.published {
            "yes"
        } else {
            "no"
        },
    );
    out!(
        "  pending work: {} ({} dirty paths, {} unsubmitted commits{})",
        if handoff.pending_work.present {
            "yes"
        } else {
            "no"
        },
        handoff.pending_work.dirty_path_count,
        handoff.pending_work.unsubmitted_commits,
        if handoff.pending_work.worktree_missing {
            ", worktree missing"
        } else {
            ""
        },
    );
    let active = handoff
        .leases_held
        .iter()
        .filter(|lease| lease.state == crate::FinishLeaseState::Active)
        .count();
    let released = handoff
        .leases_held
        .iter()
        .filter(|lease| lease.state == crate::FinishLeaseState::Released)
        .count();
    let expired = handoff
        .leases_held
        .iter()
        .filter(|lease| lease.state == crate::FinishLeaseState::Expired)
        .count();
    out!(
        "  leases: {} recorded ({} active, {} released, {} expired)",
        handoff.leases_held.len(),
        active,
        released,
        expired
    );
    match &handoff.last_gate {
        Some(gate) => out!(
            "  last gate: {} {} on tree {} at {} ({})",
            gate.gate,
            gate.status.as_str(),
            short_commit(&gate.tree_hash),
            gate.recorded_at,
            match gate.cache_source {
                crate::FinishGateCacheSource::Executed => "executed",
                crate::FinishGateCacheSource::CacheHit => "cache hit",
            }
        ),
        None => out!("  last gate: none recorded"),
    }
    match &handoff.last_graph_integrity {
        Some(graph) => out!(
            "  last graph integrity: {} on tree {} under policy {} at {}",
            graph.status.as_str(),
            short_commit(&graph.tree_hash),
            short_commit(&graph.policy_digest),
            graph.recorded_at,
        ),
        None => out!("  last graph integrity: none recorded"),
    }
    out!(
        "  cleanup safe: {}",
        if handoff.cleanup_safe { "yes" } else { "no" }
    );
    out!(
        "  next: {}",
        handoff.recommended_next_action.as_deref().unwrap_or("none")
    );
}

pub(in super::super) fn resolve_handoff_worktree(
    path: &std::path::Path,
) -> Result<PathBuf, UsageError> {
    if path.exists() {
        return Ok(crate::GitRepo::discover(path)?.root().to_path_buf());
    }
    let mut existing = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| UsageError::Message(format!("cannot resolve cwd: {error}")))?
            .join(path)
    };
    let mut missing_tail = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            return Ok(existing);
        };
        missing_tail.push(name.to_os_string());
        if !existing.pop() {
            return Ok(existing);
        }
    }
    let mut resolved = existing.canonicalize().unwrap_or(existing);
    for name in missing_tail.into_iter().rev() {
        resolved.push(name);
    }
    Ok(resolved)
}
