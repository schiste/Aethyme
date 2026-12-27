//! Adopting or reusing a session.

use super::*;

const MISSING_TASK: &str = "a session needs a task: pass --task \"<what this session is for>\"";

/// [`run_adopt`], also reporting that a plain `start` chose to reuse.
pub(in super::super) fn run_adopt_with(
    parsed: Parsed,
    auto_reuse: Option<&AutoReuse>,
) -> Result<(), UsageError> {
    let reuse_started = std::time::Instant::now();
    let context = session_context(&parsed)?;
    let path = parsed
        .positional
        .first()
        .map(PathBuf::from)
        .unwrap_or(std::env::current_dir().map_err(|e| UsageError::Message(e.to_string()))?);
    let mode = match (parsed.reuse, parsed.replace_stale) {
        (true, true) => {
            return Err(UsageError::Message(
                "--reuse and --replace-stale are mutually exclusive".into(),
            ));
        }
        (true, false) => crate::AdoptMode::Reuse,
        (false, true) => crate::AdoptMode::ReplaceStale,
        (false, false) => crate::AdoptMode::New,
    };
    if parsed.sync_integration && mode != crate::AdoptMode::Reuse {
        return Err(UsageError::Message(
            "--sync-integration requires --reuse".into(),
        ));
    }
    if mode != crate::AdoptMode::Reuse && parsed.task.is_none() {
        return Err(UsageError::Message(MISSING_TASK.into()));
    }
    // Open only after the flags are known to be consistent: a writable open
    // runs startup maintenance, which a refused command must not trigger.
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    warn_stale_broker_binary(&broker);
    // A retired checkout is not a Git repository until it is restored. Its
    // recorded path must not be the main checkout, even for reuse.
    let restoring =
        mode == crate::AdoptMode::Reuse && crate::broker::may_be_retired_checkout(&path);
    if restoring && !parsed.allow_main_checkout {
        let main = broker.main_root_path();
        let absolute = std::path::absolute(&path).unwrap_or_else(|_| path.clone());
        if same_file(&path, &main) || absolute == main {
            return Err(crate::BrokerOpError::AdoptMainCheckoutRefused {
                path: main.to_string_lossy().into_owned(),
            }
            .into());
        }
    }
    // A checkout the broker retired after its session closed is recreated
    // from the session branch, or refused with the archive holding its
    // leftovers; reuse never fails on a missing path.
    // A restore that did not complete (its partial checkout could not be
    // removed) blocks adopting anything at the path until it is resolved.
    let mut checkout_restored = None;
    if mode == crate::AdoptMode::Reuse {
        let absolute = std::path::absolute(&path).unwrap_or_else(|_| path.clone());
        if crate::cleanup_resolve::restore_incomplete(&absolute) {
            return Err(UsageError::Message(
                crate::broker::restore_incomplete_reason(&absolute),
            ));
        }
        if crate::broker::may_be_retired_checkout(&path) {
            broker.recreate_retired_checkout(&absolute)?;
            checkout_restored = crate::broker::take_last_checkout_restore();
        }
    }
    // Check the actual restored repository as well as ordinary adoption.
    refuse_new_session_on_main_checkout(&mut broker, &path, parsed.allow_main_checkout)?;
    let previous_session = if mode == crate::AdoptMode::Reuse {
        let canonical_path = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        broker
            .store()
            .session_for_worktree(canonical_path.to_string_lossy().as_ref())?
    } else {
        None
    };
    // Reusing a session another live agent holds is the attachment #393
    // describes; it needs `--take-over` like any other command for it.
    if let Some(previous) = previous_session.as_ref() {
        admit_caller(broker.store(), previous.id, parsed.take_over)?;
    }
    // Only a reused session that has a task keeps one; every other path
    // creates a session, and a session without a task is invisible to peers.
    if parsed.task.is_none()
        && previous_session
            .as_ref()
            .is_none_or(|previous| previous.task.is_none())
    {
        return Err(UsageError::Message(MISSING_TASK.into()));
    }
    let agent_identity = session_agent_identity(parsed.agent.as_deref());
    let report = broker.adopt_with_options_and_context(
        &path,
        parsed.task.as_deref(),
        crate::AdoptOptions {
            mode,
            sync_integration: parsed.sync_integration,
            planned_paths: parsed.planned_paths,
        },
        agent_identity.as_deref(),
        context,
    )?;
    if auto_reuse.is_some() {
        // The reuse's own checkout preparation (a parked checkout's restore
        // and the base refresh), as the start's allocation is for a new one.
        crate::session_churn::record(
            broker.store_ref(),
            crate::session_churn::ChurnEvent::StartReuseHit,
        );
        crate::session_churn::record_prepare(broker.store_ref(), reuse_started.elapsed());
    }
    let restore_status: String = match &checkout_restored {
        None => "the checkout was present; nothing was restored".into(),
        Some(restored) => match &restored.snapshot {
            Some(snapshot) => format!("restored from its snapshot: {}", snapshot.status),
            None => format!(
                "recreated on branch {} at {}",
                restored.branch,
                short_commit(&restored.head)
            ),
        },
    };
    let reuse_dirty_paths: Vec<String> = if auto_reuse.is_some() {
        crate::GitRepo::discover(std::path::Path::new(&report.session.worktree_path))
            .and_then(|repo| repo.dirty_paths())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    if let Some(auto) = auto_reuse {
        // On stderr so `--json` stays parseable: what an agent must know
        // before it builds on a session it did not just create.
        eprintln!(
            "note: `start` reused session {} ({}); pass --new to create a new session instead",
            report.session.id,
            auto.why()
        );
        eprintln!("note: checkout restore: {restore_status}");
        if reuse_dirty_paths.is_empty() {
            eprintln!("note: the reused checkout has no uncommitted paths");
        } else {
            eprintln!(
                "WARNING: the reused checkout has {} uncommitted path(s) from the earlier work: {}{}",
                reuse_dirty_paths.len(),
                reuse_dirty_paths
                    .iter()
                    .take(10)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", "),
                if reuse_dirty_paths.len() > 10 {
                    ", ..."
                } else {
                    ""
                }
            );
        }
    }
    telemetry::set_metric_session(report.session.id);
    bind_caller_as_holder(broker.store(), report.session.id);
    let tab_rename = crate::chau7_mcp::rename_session_tab_if_applicable(
        &report.session,
        previous_session
            .as_ref()
            .and_then(|session| session.short_name.as_deref()),
        broker
            .main_root()
            .file_name()
            .and_then(|name| name.to_str()),
    );
    for renamed in &report.renamed_targets {
        out!(
            "Renamed target: {} is now {}{}",
            renamed.from,
            renamed.to,
            match (renamed.promoted_entry_id, renamed.promoted_session_id) {
                (Some(entry), Some(session)) =>
                    format!(" (queue entry {entry}, session {session})"),
                _ => String::new(),
            }
        );
        out!("  port this session's changes onto the new path before submitting");
    }
    let guidance = crate::session_guidance::load(broker.main_root());
    let session = &report.session;
    // A reused session gets a fresh scratch directory; the old one is
    // retired once nothing uses it.
    let scratch = match report.outcome {
        crate::AdoptOutcome::Reused => broker.fresh_session_scratch(session.id),
        crate::AdoptOutcome::Created | crate::AdoptOutcome::Replaced => {
            broker.ensure_session_scratch(session.id)
        }
    };
    let planned_path_pr_overlaps = broker.cached_planned_path_pr_overlaps(
        session,
        &report.planned_explicit_leases,
        crate::clock::epoch_ms(),
    );
    if parsed.json {
        // Scope is recorded in both output modes: `--json` is the form
        // agents use, so skipping capture there drops it for most callers.
        let scopes = capture_declared_scopes(
            &mut broker,
            session.id,
            parsed.task.as_deref(),
            &parsed.declared_scopes,
            true,
        )?;
        let duplicates = broker.duplicate_work_for(session);
        let mut text = session_action_json(
            &report,
            &tab_rename,
            Some(&guidance),
            &duplicates,
            Some(&scopes),
            planned_path_pr_overlaps.as_ref(),
            None,
            Some(&scratch),
        )?;
        // A restore from a recovery archive (and a detached checkout when
        // the branch moved) is part of the answer.
        if let Some(restored) = &checkout_restored
            && let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&text)
            && let Some(object) = value.as_object_mut()
        {
            object.insert("restore".into(), serde_json::to_value(restored)?);
            text = serde_json::to_string_pretty(&value)?;
        }
        if let Some(auto) = auto_reuse
            && let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&text)
            && let Some(object) = value.as_object_mut()
        {
            object.insert(
                "start_reuse".into(),
                auto.json(&reuse_dirty_paths, &restore_status),
            );
            text = serde_json::to_string_pretty(&value)?;
        }
        out!("{}", text);
    } else {
        if let Some(restored) = &checkout_restored {
            for line in restored.lines() {
                out!("{line}");
            }
        }
        match report.outcome {
            crate::AdoptOutcome::Created => out!(
                "Created session {} on the existing worktree — {} on branch {}",
                session.id,
                session.worktree_path,
                session.branch
            ),
            crate::AdoptOutcome::Reused => {
                out!(
                    "Reusing session {} — worktree {} on branch {}",
                    session.id,
                    session.worktree_path,
                    session.branch
                );
                if let Some(auto) = auto_reuse {
                    out!(
                        "Reused session {} instead of creating a new one: {}. \
                         To start a new session anyway: {}",
                        session.id,
                        auto.why(),
                        auto.force_new
                    );
                }
            }
            crate::AdoptOutcome::Replaced => out!(
                "Replaced the prior session with session {} on the existing worktree — {} on branch {}",
                session.id,
                session.worktree_path,
                session.branch
            ),
        }
        if let Some(freshness) = &report.base_freshness {
            out!(
                "Base check: {} at {} ({})",
                freshness.relation.as_str(),
                short_commit(&freshness.target_commit),
                freshness
                    .source
                    .map(crate::SessionStartBaseEvidence::as_str)
                    .unwrap_or("unknown source")
            );
            if freshness.previous_observation_stale {
                match freshness.previous_observation_age_seconds {
                    Some(age) => out!(
                        "note: the prior base observation was {age}s old; the selected base was rechecked against the {}s reporting window",
                        freshness.max_age_seconds
                    ),
                    None => out!(
                        "note: the prior base observation age was unknown; the selected base was checked at this handoff"
                    ),
                }
            }
        }
        render_tab_rename(&tab_rename);
        if let Some(drift) = &report.default_branch
            && drift.behind > 0
        {
            out!(
                "{}: this worktree is {} commit(s) behind {}{}; catch up with \
                 `aethyme broker sync --session {}`",
                if drift.would_conflict {
                    "warning"
                } else {
                    "note"
                },
                drift.behind,
                drift.reference,
                if drift.would_conflict {
                    format!(
                        " and catching up would conflict in {}",
                        drift.conflicting_paths.join(", ")
                    )
                } else {
                    String::new()
                },
                session.id
            );
        }
        if let Some(note) = &report.default_branch_note {
            out!("note: {note}");
        }
        let _scope_capture = capture_declared_scopes(
            &mut broker,
            session.id,
            parsed.task.as_deref(),
            &parsed.declared_scopes,
            false,
        )?;
        if std::path::Path::new(&session.worktree_path) == broker.main_root() {
            out!(
                "note: main-checkout session — verification is advisory here \
                 (commits land on main before gates run); use a worktree \
                 session for enforced verification."
            );
        }
        // Pre-existing uncommitted work is not this session's, but the
        // repository's own pre-push gate validates the whole snapshot,
        // so it will fail the first push for reasons the session cannot
        // see. Saying so at adopt time is cheaper than discovering it
        // one rejected push at a time.
        if let Ok(repo) = crate::GitRepo::discover(std::path::Path::new(&session.worktree_path))
            && let Ok(dirty) = repo.dirty_paths()
            && !dirty.is_empty()
        {
            let shown = dirty.iter().take(5).cloned().collect::<Vec<_>>();
            out!(
                "warning: {} uncommitted path(s) already present in this checkout \
                 before the session began: {}{}",
                dirty.len(),
                shown.join(", "),
                if dirty.len() > shown.len() {
                    format!(", and {} more", dirty.len() - shown.len())
                } else {
                    String::new()
                }
            );
            out!(
                "         they are not owned by this session, and a repository \
                 pre-push gate validates the whole snapshot — commit or set them \
                 aside, or adopt an isolated worktree instead."
            );
        }
        if let Some(sync) = &report.integration_sync {
            let summary = match sync.outcome {
                crate::AdoptIntegrationSyncOutcome::AlreadyCurrent => "already current",
                crate::AdoptIntegrationSyncOutcome::FastForwarded => "fast-forwarded",
            };
            out!(
                "Integration synchronization: {summary} ({} -> {}, {} at {})",
                short_commit(&sync.before_head),
                short_commit(&sync.after_head),
                sync.integration_branch,
                short_commit(&sync.integration_head),
            );
        }
        if let Some(carried) = &report.carried_ownership {
            out!(
                "Ownership: carried from session {} (baseline {}); its {} unsubmitted commit(s) stay session-owned",
                carried.from_session,
                short_commit(&carried.baseline),
                carried.pending_owned_commits,
            );
        }
        if let Some(drift) = &report.integration_drift {
            out!(
                "Integration drift: {} (session HEAD {}, {} HEAD {}; {} ahead, {} behind)",
                drift.relation.as_str(),
                short_commit(&drift.session_head),
                drift.integration_branch,
                short_commit(&drift.integration_head),
                drift.ahead_commits,
                drift.behind_commits,
            );
            if !drift.overlapping_changed_paths.is_empty() {
                out!("Overlapping changed paths:");
                for path in &drift.overlapping_changed_paths {
                    out!("  {path}");
                }
            }
            if let Some(warning) = &drift.warning {
                out!("Warning: {warning}");
            }
            out!("Safe next action: {}", drift.safe_next_action);
        }
        render_guidance(&guidance);
        render_scratch(&scratch);
        render_planned_explicit_leases(&report.planned_explicit_leases);
        super::super::leases::render_lease_overlaps(&report.lease_overlaps);
        if let Some(check) = &planned_path_pr_overlaps {
            render_planned_path_pr_overlaps(check);
        }
        render_preparation_status(&report.preparation, false)?;
        if let Some(line) = broker.pr_overlap_heads_up(session) {
            out!("{line}");
        }
        render_duplicate_work(session.id, &broker.duplicate_work_for(session));
    }
    Ok(())
}
