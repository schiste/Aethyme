//! The flags that take no value.

use super::*;

pub(super) fn output_switch(parsed: &mut Parsed, arg: &str) -> bool {
    match arg {
        "--json" | "--json-output" => parsed.json = true,
        "--non-interactive" => parsed.non_interactive = true,
        "--summary" => parsed.summary = true,
        "--compact" => parsed.compact = true,
        "--session-view" => parsed.session_view = true,
        "--full" => parsed.full = true,
        "--plan" => parsed.push_plan = true,
        "--refresh" => parsed.refresh = true,
        "--follow" => parsed.follow = true,
        "--detail" => parsed.detail = true,
        "--active" => parsed.active = true,
        "--measure" => parsed.measure = true,
        "--timings" => parsed.timings = true,
        "--stdout" => parsed.stdout = true,
        "--include-task" => parsed.include_task = true,
        "--offline" => parsed.offline = true,
        // Accepted for compatibility: every submit verifies only.
        "--verify-only" => {}
        _ => return false,
    }
    true
}

pub(super) fn session_switch(parsed: &mut Parsed, arg: &str) -> bool {
    match arg {
        "--force" => parsed.force = true,
        "--check" => parsed.check = true,
        "--dispatch" => parsed.dispatch = true,
        "--reuse" => parsed.reuse = true,
        "--new" => parsed.new_session = true,
        "--adopt" => parsed.adopt = true,
        "--replace-stale" => parsed.replace_stale = true,
        "--take-over" => parsed.take_over = true,
        "--unstack" => parsed.unstack = true,
        "--keep-worktree" => parsed.keep_worktree = true,
        "--open-pr" => parsed.open_pr = true,
        "--preverify" => parsed.preverify = true,
        "--chau7" => parsed.chau7 = true,
        "--ref-write-acknowledged" => parsed.ref_write_acknowledged = true,
        "--allow-main-checkout" => parsed.allow_main_checkout = true,
        "--sync-integration" => parsed.sync_integration = true,
        "--allow-parallel" => parsed.allow_parallel = true,
        "--no-wait" => parsed.no_wait = true,
        "--destructive" => parsed.destructive = true,
        "--inspect-remote" => parsed.inspect_remote = true,
        _ => return false,
    }
    true
}

pub(super) fn cleanup_switch(parsed: &mut Parsed, arg: &str) -> bool {
    match arg {
        "--all" => parsed.all = true,
        "--all-cleaned" => parsed.all_cleaned = true,
        "--archive" => parsed.archive = true,
        "--batch" => parsed.cleanup_batch = true,
        "--allow-adopted" => parsed.allow_adopted = true,
        "--archive-ignored-directories" => parsed.archive_ignored_directories = true,
        "--retire" => parsed.retire = true,
        "--abandon" => parsed.abandon = true,
        "--apply" => parsed.apply = true,
        "--dry-run" => parsed.dry_run = true,
        "--reclaim-mcp" => parsed.reclaim_mcp = true,
        "--include-active-gate-cache" => parsed.include_active_gate_cache = true,
        "--exclude-orphans" => parsed.exclude_orphans = true,
        "--full-scan" => parsed.full_scan = true,
        _ => return false,
    }
    true
}

pub(super) fn check_switch(parsed: &mut Parsed, arg: &str) -> bool {
    match arg {
        "--fix-version" => parsed.fix_version = true,
        "--with-gate" => parsed.with_gate = true,
        "--fetch" => parsed.fetch = true,
        "--detach" => parsed.detach = true,
        "--from-provider" => parsed.from_provider = true,
        "--worktree-policy" => parsed.worktree_policy = true,
        "--report-existing" => parsed.report_existing = true,
        "--include-drafts" => parsed.include_drafts = true,
        "--include-existing" => parsed.include_existing = true,
        "--auto-watch" => parsed.auto_watch = true,
        "--no-cache" => parsed.no_cache = true,
        "--probe" => parsed.probe = true,
        "--resolve" => parsed.resolve = true,
        "--failed" => parsed.outcome_failed = true,
        "--recovered" => parsed.outcome_recovered = true,
        _ => return false,
    }
    true
}
