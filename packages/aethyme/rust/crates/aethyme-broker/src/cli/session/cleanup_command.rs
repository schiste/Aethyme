//! `broker cleanup`.

use super::*;

/// `broker cleanup`.
pub(in super::super) fn run_cleanup(parsed: Parsed) -> Result<(), UsageError> {
    match parsed.positional.first().map(String::as_str) {
        Some("audit") => return run_cleanup_audit(parsed),
        Some("jj-workspaces") => return run_cleanup_jj_workspaces(parsed),
        Some("resolve") => return run_cleanup_resolve(parsed),
        _ => {}
    }
    let bulk_plan = parsed.all_cleaned && !parsed.apply;
    if parsed.read_only_snapshot && !bulk_plan {
        return Err(UsageError::Message(
            "cleanup apply and single-session removal require the current writable repository database; --read-only-snapshot is available only for the --all-cleaned plan".into(),
        ));
    }
    // Every check below reads only the parsed arguments. Each runs before the
    // broker opens: a writable open resumes GC maintenance and its bounded
    // sweep, so a command refused for a usage error must not reach it.
    let scope = if parsed.all_cleaned {
        if !parsed.positional.is_empty() || parsed.force || parsed.dry_run {
            return Err(UsageError::Message(
                "cleanup --all-cleaned takes no session id, --force, or --dry-run; planning is already the default and --apply removes only revalidated eligible worktrees"
                    .into(),
            ));
        }
        if !parsed.apply && parsed.confirm.is_some() {
            return Err(UsageError::Message(
                "cleanup --all-cleaned --confirm requires --apply; review the current plan first"
                    .into(),
            ));
        }
        let scope = match (parsed.closed_before_ms, parsed.cleanup_after_session, parsed.limit) {
            (None, None, None) => None,
            (Some(before), after, Some(limit)) if before > 0 && after.unwrap_or(0) >= 0 && (1..=1000).contains(&limit) => Some((before, after.unwrap_or(0), limit)),
            _ => return Err(UsageError::Message("scoped cleanup requires --closed-before-ms and --limit (1-1000), with optional non-negative --after-session".into())),
        };
        // Only the digest comparison needs the plan; its shape does not.
        if parsed.apply
            && !parsed.confirm.as_deref().is_some_and(|confirm| {
                confirm.len() == 64 && confirm.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        {
            return Err(crate::BrokerOpError::CleanupConfirmationNotSha256.into());
        }
        scope
    } else {
        None
    };
    let single_session = if parsed.all_cleaned {
        None
    } else {
        if parsed.closed_before_ms.is_some()
            || parsed.cleanup_after_session.is_some()
            || parsed.limit.is_some()
        {
            return Err(UsageError::Message(
                "cleanup scope flags require --all-cleaned".into(),
            ));
        }
        if parsed.apply {
            return Err(UsageError::Message(
                "cleanup <session-id> does not take --apply; use the exact command after finish reports cleanup safe"
                    .into(),
            ));
        }
        // The table admits these for `--all-cleaned`; for one session they
        // would be dropped, and `--dry-run` would then clean for real.
        if let Some(flag) = [
            ("--dry-run", parsed.dry_run),
            ("--confirm", parsed.confirm.is_some()),
            ("--detail", parsed.detail),
        ]
        .into_iter()
        .find_map(|(flag, given)| given.then_some(flag))
        {
            return Err(UsageError::Exit {
                message: format!(
                    "cleanup <session-id> does not take {flag}; it applies to cleanup --all-cleaned"
                ),
                code: crate::exit_status::USAGE,
            });
        }
        let id: i64 = parsed
            .positional
            .first()
            .ok_or(UsageError::Message(
                "cleanup requires a session id or --all-cleaned".into(),
            ))?
            .parse()
            .map_err(|_| UsageError::Message("session id must be an integer".into()))?;
        Some(id)
    };
    // The default bulk plan is diagnostic and removes nothing. Read a
    // compatibility snapshot so an unavailable bound worktree root can be
    // reported as a blocked item instead of failing before planning. Apply
    // and single-session cleanup still use the strictly validated writable DB.
    let mut broker = open_broker(bulk_plan)?;
    if let Some(id) = single_session {
        broker.cleanup(id, parsed.force)?;
        if parsed.json {
            out!("{{\"cleaned\":{id}}}");
        } else {
            out!("Cleaned session {id}.");
        }
    } else {
        let report = broker.cleanup_cleaned_worktrees_scoped(
            parsed.apply,
            parsed.confirm.as_deref(),
            scope,
        )?;
        if parsed.json {
            out!("{}", serde_json::to_string_pretty(&report)?);
        } else {
            render_cleanup_sweep_report(&report, parsed.detail);
        }
    }
    Ok(())
}
