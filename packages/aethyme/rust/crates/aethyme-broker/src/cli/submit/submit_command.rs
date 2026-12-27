//! `broker submit`.

use super::*;

pub(in super::super) fn run_submit(
    parsed: Parsed,
    coordinator: Option<i64>,
) -> Result<(), UsageError> {
    let session = parsed
        .session
        .ok_or(UsageError::Message("submit requires --session <id>".into()))?;
    crate::agent_hook::knowledge::refusal::checking(session);
    let _git_scope = crate::phase_telemetry::git_caller("submit");
    let open_started = std::time::Instant::now();
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let open_ms = open_started.elapsed().as_millis() as u64;
    let preflight_started = std::time::Instant::now();
    let preflight = contract_preflight(&mut broker, session);
    let preflight_ms = preflight_started.elapsed().as_millis() as u64;
    telemetry::set_command_metric_details(serde_json::json!({"phase_timings_ms": {
        "broker_open": open_ms, "contract_preflight": preflight_ms,
    }}));
    preflight?;
    // A stale session branch is caught up with the default branch before it
    // is verified. Only a conflict refuses; see `session_freshen`.
    // One catch-up at a time per session, held through the submission.
    let freshen_lock = if parsed.read_only_snapshot {
        None
    } else {
        broker.session_freshen_lock(session)
    };
    let freshened = if parsed.read_only_snapshot {
        None
    } else if freshen_lock.is_none() {
        // Another push, submit or sync is catching this session up: do not
        // race it; submit proceeds without freshening.
        Some(crate::FreshenReport::not_run(
            crate::session_freshen::FreshenStage::Submit,
            "locked",
        ))
    } else {
        let outcome =
            broker.freshen_session_branch(session, crate::session_freshen::FreshenStage::Submit);
        if let Some(reason) = outcome.refusal {
            if parsed.json {
                out!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "submitted": false,
                        "freshened": outcome.report,
                    }))?
                );
            }
            return Err(UsageError::Exit {
                message: reason,
                code: crate::exit_status::REFUSED,
            });
        }
        if !parsed.json
            && let Some(notice) = &outcome.report.notice
        {
            out!("{notice}");
        }
        Some(outcome.report)
    };
    // Catch-up can move both the tracking ref and the session head. Measure
    // the committed change only once, after those inputs have settled.
    let file_rules_started = std::time::Instant::now();
    let file_rules = file_rules_preflight(&broker, session, parsed.json)?;
    let file_rules_ms = file_rules_started.elapsed().as_millis() as u64;
    // Preflight (dogfood feedback 2026-07-14): show exactly what
    // will be submitted before anything runs — and warn about
    // uncommitted work, which never integrates.
    if !parsed.json
        && let Ok(info) = broker.store().session(session)
        && let Ok(checkout) = crate::GitRepo::discover(std::path::Path::new(&info.worktree_path))
    {
        let plan = broker.submission_plan(session)?;
        render_submission_plan(&plan, &checkout);
        if let Ok(uncommitted) = checkout.uncommitted_summary()
            && !uncommitted.is_empty()
        {
            out!(
                "  ⚠ uncommitted changes NOT included (only committed work integrates): {}",
                uncommitted.describe(5)
            );
        }
    }
    // Opt-in collaboration capture (#660). Off unless `[collaboration]`
    // asks for it, and then this is exactly the legacy submit.
    // Discard timings from any earlier submit in this process.
    drop(crate::submit_progress::take_phase_timings());
    let submit_started = std::time::Instant::now();
    let cache = if parsed.no_cache {
        crate::CachePolicy::Bypass
    } else {
        crate::CachePolicy::Use
    };
    let submitted = match coordinator {
        Some(coordinator) => {
            crate::collaboration_submit::submit_queued(&mut broker, session, cache, coordinator)
        }
        None => crate::collaboration_submit::submit(&mut broker, session, cache),
    };
    let mut phases = crate::submit_progress::take_phase_timings().unwrap_or_default();
    phases.insert("broker_open".into(), open_ms);
    phases.insert("contract_preflight".into(), preflight_ms);
    phases.insert("file_rules_preflight".into(), file_rules_ms);
    phases.insert(
        "submission_total".into(),
        submit_started.elapsed().as_millis() as u64,
    );
    telemetry::set_command_metric_details(serde_json::json!({"phase_timings_ms": phases}));
    let (outcome, capture) = match submitted? {
        crate::collaboration_submit::CaptureSubmit::Submitted { outcome, capture } => {
            (*outcome, capture)
        }
        crate::collaboration_submit::CaptureSubmit::Refused(report) => {
            if parsed.json {
                out!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "submitted": false,
                        "collaboration_capture": report,
                    }))?
                );
            } else {
                eprintln!("✗ {}", report.summary());
            }
            return Err(UsageError::Exit {
                message: "required collaboration capture was not acknowledged; nothing was \
                          submitted"
                    .into(),
                code: crate::exit_status::REFUSED,
            });
        }
        crate::collaboration_submit::CaptureSubmit::HeadMoved { report, error } => {
            // The acknowledged capture retains a commit that was not
            // submitted; it is harmless and answers again if that commit is
            // ever submitted.
            if parsed.json {
                out!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "submitted": false,
                        "error": {
                            "code": "captured_head_moved",
                            "message": error.to_string(),
                        },
                        "collaboration_capture": report,
                    }))?
                );
            } else {
                out!("{}", report.summary());
            }
            return Err(UsageError::Exit {
                message: error.to_string(),
                code: crate::exit_status::for_broker_error(&error),
            });
        }
    };
    crate::agent_hook::knowledge::refusal::failed(&outcome.gate_outcomes);
    if let Some(batch) = &outcome.queued_batch {
        if parsed.json {
            out!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "freshened": freshened,
                    "queued_batch": batch,
                    "landed": false,
                    "next_action": if session == batch.coordinator {
                        "Use the authorized group merge workflow for this exact candidate"
                    } else {
                        "Wait for the named coordinator to handle the exact group candidate"
                    },
                    "collaboration_capture": capture.map(|capture| capture.finish(&broker)),
                }))?
            );
        } else {
            out!(
                "Verified the queued group as one candidate {}.",
                batch.candidate
            );
            out!(
                "  verifier session {}, delivery coordinator session {}",
                batch.verifier,
                batch.coordinator
            );
            if session == batch.coordinator {
                out!("  next: use the authorized group merge workflow for this exact candidate");
            } else {
                out!("  next: wait for the named coordinator to handle the exact group candidate");
            }
            if let Some(capture) = capture {
                out!("{}", capture.finish(&broker).summary());
            }
        }
        return Ok(());
    }
    if parsed.json {
        match capture {
            None => out!(
                "{}",
                serde_json::to_string_pretty(&WithFreshened {
                    outcome: &outcome,
                    freshened: &freshened,
                    file_rules: &file_rules,
                })?
            ),
            Some(capture) => {
                let report = capture.finish(&broker);
                out!(
                    "{}",
                    serde_json::to_string_pretty(&crate::collaboration_submit::WithCapture {
                        outcome: &WithFreshened {
                            outcome: &outcome,
                            freshened: &freshened,
                            file_rules: &file_rules,
                        },
                        collaboration_capture: &report,
                    })?
                );
            }
        }
        let code = submission_exit_code(&outcome);
        if code != crate::exit_status::SUCCESS {
            return Err(UsageError::SilentExit(code));
        }
        return Ok(());
    }
    // The legacy verdict is printed first; an advisory capture runs after it
    // and only adds a line. Its outcome never replaces the legacy result.
    let legacy = render_submit_text(&mut broker, &outcome);
    if let Some(capture) = capture {
        out!("{}", capture.finish(&broker).summary());
    }
    legacy
}
