//! `broker events`, `init` and `certify`.

use super::*;

/// `broker events`.
pub(in super::super) fn run_events(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.positional.first().map(String::as_str) == Some("prune") {
        let keep_days = parsed.keep_days.ok_or(UsageError::Message(
            "events prune requires --keep-days <n>".into(),
        ))?;
        let mut broker = open_broker(parsed.read_only_snapshot)?;
        let cutoff = now_ms() - keep_days * 24 * 60 * 60 * 1000;
        let removed = broker.store().prune_events_before(cutoff)?;
        if parsed.json {
            out!("{{\"pruned\":{removed}}}");
        } else {
            out!("Pruned {removed} event(s) older than {keep_days} day(s).");
        }
        return Ok(());
    }
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    if let Some(session_id) = parsed.session {
        broker.store_ref().session(session_id)?;
    }
    let mut cursor = parsed.since.unwrap_or(0);
    // Register before reading so a commit between the first query and wait is
    // buffered by the OS watcher and cannot be missed.
    let event_wakeup = if parsed.follow {
        let path = crate::broker_db_path(broker.main_root())?;
        Some(
            super::super::event_watch::EventWakeup::watch_database(&path)
                .map_err(UsageError::Message)?,
        )
    } else {
        None
    };
    // --follow survives transient read errors (e.g. a checkpoint
    // or a busy writer) with bounded retries instead of dying.
    let mut consecutive_errors = 0u32;
    loop {
        let events = match if let Some(session_id) = parsed.session {
            broker.store().session_events_after_filtered(
                session_id,
                cursor,
                1000,
                parsed.kind.as_deref(),
            )
        } else {
            broker
                .store()
                .events_after_filtered(cursor, 1000, parsed.kind.as_deref())
        } {
            Ok(events) => {
                consecutive_errors = 0;
                events
            }
            Err(err) if parsed.follow && consecutive_errors < 5 => {
                consecutive_errors += 1;
                eprintln!("events: transient read error ({err}); retrying");
                if let Some(event_wakeup) = &event_wakeup {
                    event_wakeup
                        .wait_timeout(std::time::Duration::from_millis(700))
                        .map_err(UsageError::Message)?;
                }
                continue;
            }
            Err(err) => return Err(err.into()),
        };
        for event in &events {
            cursor = event.id;
            if parsed.json {
                out!("{}", serde_json::to_string(event)?);
            } else {
                out!(
                    "{:<6} {} {:<28} sid={} {}",
                    event.id,
                    event.ts,
                    event.kind,
                    event
                        .session_id
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| "-".into()),
                    event.payload_json.as_deref().unwrap_or(""),
                );
            }
        }
        if !parsed.follow {
            break;
        }
        // A full page may have more rows behind it already. Waiting for a
        // future database write here would strand that backlog indefinitely.
        if events.len() == 1000 {
            continue;
        }
        if let Some(event_wakeup) = &event_wakeup {
            event_wakeup.wait().map_err(UsageError::Message)?;
        }
    }
    Ok(())
}

/// `broker init`.
pub(in super::super) fn run_init(parsed: Parsed) -> Result<(), UsageError> {
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    let report = crate::init::guided_init(&cwd)?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        out!("Phase 1/4 — certify (read-only):");
        print_checks(&report.certify.checks);
        let Some(scaffold) = &report.scaffold else {
            out!();
            return Err(UsageError::Message(
                "certification failed — fix the FAIL items above, then re-run \
                 `aethyme init` (nothing was written)"
                    .into(),
            ));
        };
        out!();
        out!("Phase 2/4 — scaffold (deterministic, only-if-missing):");
        print_checks(&scaffold.checks);
        out!();
        out!("Phase 3/4 — gates draft (adaptive):");
        match &report.gates {
            Some(gates) => print_checks(&gates.checks),
            None => out!(
                "{:<8} {:<28} .aethyme/gates.toml already present — drafting skipped",
                "skip",
                "gates.draft"
            ),
        }
        out!();
        out!("Phase 4/4 — prepare draft (adaptive):");
        match &report.prepare {
            Some(prepare) => print_checks(&prepare.checks),
            None => out!(
                "{:<8} {:<28} .aethyme/prepare.toml already present — drafting skipped",
                "skip",
                "prepare.draft"
            ),
        }
        out!();
        let write_checks: Vec<&crate::init::Check> = scaffold
            .checks
            .iter()
            .chain(report.gates.iter().flat_map(|g| g.checks.iter()))
            .chain(report.prepare.iter().flat_map(|p| p.checks.iter()))
            .collect();
        let existing: Vec<&str> = write_checks
            .iter()
            .filter(|c| c.status == crate::init::CheckStatus::Pass)
            .map(|c| c.id)
            .collect();
        if !existing.is_empty() {
            out!("Already existed (untouched): {}", existing.join(", "));
        }
        if report.changed {
            out!("Created this run:");
            for check in write_checks
                .iter()
                .filter(|c| c.status == crate::init::CheckStatus::Created)
            {
                out!("  - {} — {}", check.id, check.detail);
            }
        } else {
            out!(
                "Nothing created — this repository was already set up \
                 (init is idempotent)."
            );
        }
        out!();
        out!("Repository initialized.");
        out!();
        out!(
            "{}",
            crate::render_readiness_text(&report.readiness).trim_end()
        );
        out!();
        out!("Product knowledge: `aethyme knowledge coverage` shows which source has it.");
    }
    if !report.certified() {
        return Err(UsageError::Message("initialization failed".into()));
    }
    Ok(())
}

/// `broker certify` | `broker scaffold`.
pub(in super::super) fn run_certify_scaffold(
    parsed: Parsed,
    subcommand: &str,
) -> Result<(), UsageError> {
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    let report = if subcommand == "certify" {
        crate::init::certify(&cwd)?
    } else {
        crate::init::scaffold(&cwd)?
    };
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_checks(&report.checks);
        out!();
        if report.certified() {
            if subcommand == "certify" {
                out!("Certified (read-only — nothing written).");
            } else {
                out!("Scaffolding done — review the drafts, then run `aethyme certify`.");
            }
        } else {
            return Err(UsageError::Message("FAIL items above must be fixed".into()));
        }
    }
    if !report.certified() {
        return Err(UsageError::Message("certification failed".into()));
    }
    Ok(())
}
