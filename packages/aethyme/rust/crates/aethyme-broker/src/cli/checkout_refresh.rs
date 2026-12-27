//! Keeping the primary checkout current.

use super::*;

/// Keep the repository's primary checkout current before broker commands
/// inspect it. A linked session worktree is never moved here; it has the
/// explicit `broker sync --session <id>` path instead.
pub(super) fn maybe_fast_forward_main_checkout(args: &[String], mode: &CompatibilityMode) {
    // A new session fetches its own upstream and allocates an independent
    // checkout. Scanning or moving the primary checkout is unrelated work,
    // can wait on its index, and can run expensive user Git hooks.
    let creates_new_session = match args.first().map(String::as_str) {
        // Parse flags rather than scanning raw tokens: task/path values may
        // themselves equal an option. Invalid requests need no maintenance.
        Some("start") => !parse(&args[1..])
            .is_ok_and(|parsed| parsed.adopt || parsed.reuse || parsed.replace_stale),
        Some("start-agent") => true,
        _ => false,
    };
    if creates_new_session || !matches!(mode, CompatibilityMode::Normal) || routine_status(args) {
        return;
    }
    // Only the everyday public commands keep the checkout current. Hooks run
    // inside a Git operation (a commit, a push) and must never move HEAD
    // under it, and advanced plumbing (`git`, `gh`, `gates`, …, resolved
    // here without its `advanced` prefix) acts on the checkout exactly as its
    // caller found it, within its own time budget.
    if !matches!(
        args.first().map(String::as_str),
        Some("status" | "start" | "sync" | "push" | "submit" | "train" | "finish")
    ) {
        return;
    }
    let Ok(cwd) = std::env::current_dir() else {
        return;
    };
    let Ok(checkout) = crate::GitRepo::discover(&cwd) else {
        return;
    };
    let Ok(main_root) = checkout.main_root() else {
        return;
    };
    let (Ok(checkout_root), Ok(main_root)) =
        (checkout.root().canonicalize(), main_root.canonicalize())
    else {
        return;
    };
    if checkout_root != main_root {
        return;
    }

    let trigger = safe_command_surface(args)
        .map(|surface| format!("broker.{surface}"))
        .unwrap_or_else(|| "broker.unknown".to_string());
    let attempt = crate::main_checkout_sync::foreground_attempt(&checkout, &main_root, &trigger);
    let observed = attempt.observed;
    match attempt.outcome {
        crate::main_checkout_sync::SyncOutcome::Current
        | crate::main_checkout_sync::SyncOutcome::NoUpstream => {}
        crate::main_checkout_sync::SyncOutcome::Held(hold) => {
            // A switched-off sync and a checkout parked on another branch are
            // deliberate states: recorded for `status`, not repeated here on
            // every command.
            report_main_checkout_hold(&hold);
        }
        crate::main_checkout_sync::SyncOutcome::Advanced {
            from,
            to,
            commits,
            remaining,
        } => {
            let branch = observed.branch.unwrap_or_default();
            let upstream_ref = observed.upstream_ref.unwrap_or_default();
            let payload = crate::events::broker_checkout_fast_forwarded_payload(
                &trigger,
                &branch,
                &upstream_ref,
                &from,
                &to,
            );
            let recorded = crate::BrokerStore::open_in_repo(&main_root).and_then(|mut store| {
                store.append_event(
                    crate::events::BROKER_CHECKOUT_FAST_FORWARDED,
                    None,
                    Some(&payload),
                )
            });
            crate::warn_unrecorded("record the main-checkout fast-forward event", recorded);
            eprintln!(
                "Updated main checkout: {branch} fast-forwarded from {from} to {to} ({upstream_ref})."
            );
            if let Some(count) = observed.local_changes.filter(|count| *count > 0) {
                eprintln!("  {commits} commit(s); {count} local change(s) left as they were.");
            }
            if let Some(hold) = remaining {
                report_main_checkout_hold(&hold);
            }
        }
    }
}

/// Print why the primary checkout was held, except for deliberate states
/// (sync switched off, another branch checked out, `status` leaving a dirty
/// checkout to the background sync), which `status` reports instead.
fn report_main_checkout_hold(hold: &crate::main_checkout_sync::Hold) {
    if !matches!(
        hold.reason,
        crate::SyncReason::Disabled
            | crate::SyncReason::NotOnDefaultBranch
            | crate::SyncReason::DeferredToBackground
    ) {
        report_main_checkout_unchanged(&hold.message, &hold.command);
    }
}

fn report_main_checkout_unchanged(reason: &str, command: &str) {
    eprintln!("warning: left the main checkout unchanged: {reason}. Run: {command}");
}
