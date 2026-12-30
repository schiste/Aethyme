//! Open the broker and route one event to its handler.

use super::*;

/// Resolve the broker, dispatch the event, and swallow every failure.
///
/// `None` means "could not act" and is indistinguishable from `Silent`
/// to the caller; the distinction exists only so tests can tell a
/// deliberate silence from an unreachable broker.
pub(super) fn decide(
    event: HookEvent,
    repo: Option<&str>,
    event_json: &serde_json::Value,
    running_build_banner: Option<&str>,
    resolved: &mut Option<(std::path::PathBuf, i64)>,
) -> Option<HookOutcome> {
    let cwd = match repo {
        Some(path) => std::path::PathBuf::from(path),
        None => std::env::current_dir().ok()?,
    };
    // PostToolUse is the turn boundary right after a tool call, which is
    // where a note from another session reaches an agent mid-task. It records
    // no liveness (a database write per tool call for what UserPromptSubmit
    // and Stop already carry): a read-only snapshot answers "anything unread?"
    // and the store is opened for writing only when there is a note to hand
    // over.
    if event == HookEvent::PostToolUse {
        return Some(append_context(
            on_post_tool_use(&cwd),
            crate::command_costs::take_feedback(),
        ));
    }

    if event == HookEvent::PreToolUse
        && let Some(reason) = knowledge::answers_for_owner(event_json)
    {
        return Some(HookOutcome::Deny(reason));
    }

    // A test or build about to start while memory is short. Read before any
    // repository state: it concerns the host, not this checkout.
    let memory = (event == HookEvent::PreToolUse)
        .then(|| crate::memory_guard::before_command(event_json))
        .flatten();
    if let Some(crate::memory_guard::Verdict::Refuse(reason)) = memory {
        return Some(HookOutcome::Deny(reason));
    }

    // A pre-tool event without a known write target has no coordination
    // decision to make. Classify it before opening any repository state.
    let (targets, primary) = if event == HookEvent::PreToolUse {
        let targets = write_targets(event_json);
        // Filesystem-only classification (see [`crate::primary_checkout`]):
        // empty, and free of any repository or database read, unless a path or
        // command really is in an enrolled primary checkout.
        let primary = primary_checkout_findings(event_json, &cwd, &targets);
        if targets.is_empty() && primary.is_empty() {
            crate::phase_telemetry::add("hook_no_write_target", std::time::Duration::ZERO);
            return Some(match memory {
                Some(crate::memory_guard::Verdict::Advise(text)) => HookOutcome::Context(text),
                _ => HookOutcome::Silent,
            });
        }
        (targets, primary)
    } else {
        (Vec::new(), PrimaryFindings::default())
    };

    // The installation notice describes the machine, not the repository, so it
    // is computed before the broker is opened and survives an open that fails.
    // A broker that will not open is one of the things a mismatched router and
    // engine can produce, and that is the moment the notice is worth most.
    let mut installation_notice = match event {
        HookEvent::SessionStart => {
            crate::install_health::session_start_warnings_with_build(now_ms(), running_build_banner)
        }
        _ => Vec::new(),
    };
    // Managed MCP servers: repair agent configuration entries when the owner
    // turned `mcp.repair_on_session_start` on (off by default: one absent
    // settings file read). Bounded to 2 s, silent on a no-op.
    if event == HookEvent::SessionStart
        && let Some(notice) = crate::mcp::repair::session_start_notice()
    {
        installation_notice.push(notice);
    }

    // PreToolUse is the highest-frequency event that reaches the broker,
    // and it only reads. A snapshot keeps it off the write lock. A prompt and
    // a stop are waited for by the agent, so they leave the artifact sweep and
    // its worker to SessionStart and regular broker commands.
    let broker = match event {
        HookEvent::PreToolUse => Broker::open_snapshot(&cwd).ok(),
        HookEvent::UserPromptSubmit | HookEvent::Stop => {
            // Keep normal writable recovery, coordination and confirmed GC journals.
            let _span = crate::phase_telemetry::span("broker_open");
            Broker::open_for_cleanup_resolve(&cwd).ok()
        }
        _ => Broker::open(&cwd).ok(),
    };
    let Some(mut broker) = broker else {
        return installation_context(&installation_notice);
    };
    let canonical = std::fs::canonicalize(&cwd).unwrap_or(cwd);
    let session = current_session(&mut broker, &canonical);
    // Reuse only the exact live checkout found by this invocation. Nested,
    // missing and closed sessions retain the normal metric discovery path.
    if matches!(event, HookEvent::UserPromptSubmit | HookEvent::SessionStart)
        && let Some(s) = session.as_ref()
        && !s.status.is_closed()
        && std::path::Path::new(&s.worktree_path) == canonical
    {
        *resolved = Some((broker.main_root().to_path_buf(), s.id));
    }

    // An agent often stays in the main checkout while its session lives in a
    // worktree. Its directory then names no session, but its process does.
    let held = if session.is_none()
        && matches!(event, HookEvent::SessionStart | HookEvent::UserPromptSubmit)
    {
        crate::session_holder::held_by_caller(broker.store_ref())
    } else {
        Vec::new()
    };

    let outcome = match event {
        HookEvent::SessionStart => {
            let start = on_session_start(&mut broker, &canonical, session.as_ref(), &held);
            let scoped = session.as_ref().filter(|session| {
                !session.status.is_closed() && !matches!(start, HookOutcome::Deny(_))
            });
            let own = scoped.map(|session| {
                own_view_update(&broker, session, true).unwrap_or_else(|| {
                    format!(
                        "Aethyme session {}\nNext: aethyme broker status --session {}",
                        session.id, session.id
                    )
                })
            });
            let task = scoped.and_then(|session| {
                reminder(
                    broker.main_root(),
                    broker.store_ref(),
                    session,
                    Moment::ContextStart,
                )
            });
            let peers = scoped.and_then(|session| peer_view_update(&broker, session, true));
            knowledge::start::reset(&broker, event_json);
            let context = if matches!(start, HookOutcome::Deny(_)) {
                None
            } else {
                scoped
                    .or_else(|| held.first().filter(|_| session.is_none()))
                    .and_then(|s| knowledge::start::hook(&broker, s, event_json))
            };
            with_installation_notice(
                append_context(
                    append_context(append_context(append_context(start, own), task), peers),
                    context,
                ),
                &installation_notice,
            )
        }
        HookEvent::UserPromptSubmit => {
            let outcome = on_user_prompt_submit(&mut broker, session.as_ref(), &held);
            if matches!(outcome, HookOutcome::Deny(_)) {
                outcome
            } else {
                append_context(
                    append_context(outcome, knowledge::answer(&broker, event_json)),
                    knowledge::recheck::prompt(
                        &broker,
                        &session.iter().chain(&held).collect::<Vec<_>>(),
                        event_json,
                    ),
                )
            }
        }
        HookEvent::PreToolUse => {
            let coordination = if targets.is_empty() {
                HookOutcome::Silent
            } else {
                on_pre_tool_use(&mut broker, session.as_ref(), &targets)
            };
            let outcome = append_context(coordination, primary_checkout_warning(&broker, &primary));
            if matches!(outcome, HookOutcome::Deny(_)) {
                outcome
            } else {
                let governing = knowledge::touch::edit(&broker, event_json, &targets);
                append_context(outcome, governing)
            }
        }
        HookEvent::Stop => {
            if let Err(error) = touch(&mut broker, session.as_ref()) {
                crate::warn_unrecorded::<(), _>("record stopped session activity", Err(error));
            } else if crate::insights::turn::enabled()
                && let Some(session) = session.as_ref()
            {
                crate::insights::turn::record(broker.store(), session, event_json);
            }
            HookOutcome::Silent
        }
        HookEvent::PostToolUse => HookOutcome::Silent,
    };
    // Closing the last connection to a database checkpoints its WAL.
    let _close = crate::phase_telemetry::span("hook_broker_close");
    drop(broker);
    Some(outcome)
}
