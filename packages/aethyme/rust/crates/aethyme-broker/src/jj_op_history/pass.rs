//! One trim pass and the gap to the next.

use super::*;

/// One pass on the repository at `main_root` (`.jj/repo` below it).
pub(crate) fn run_pass(main_root: &Path, settings: &Settings, deadline: Instant) -> TrimSummary {
    let repo = main_root.join(".jj").join("repo");
    let marker = main_root.join(".aethyme").join("run").join(ABANDON_MARKER);
    let mut held = Duration::ZERO;
    let mut summary = trim(
        &Paths {
            repo: &repo,
            marker: &marker,
        },
        settings,
        SystemTime::now(),
        deadline,
        &mut Hooks {
            abandon: &mut |keep, pinned, workspaces| {
                abandon_with_jj(
                    main_root,
                    keep,
                    pinned,
                    workspaces,
                    &settings.guard,
                    &mut held,
                )
            },
            before_unlink: &mut crate::gc::unattended_pacing::before_unattended_unlink,
            after_unlink: &mut crate::gc::unattended_pacing::after_unattended_unlink,
        },
    );
    summary.lock_held_ms = held.as_millis() as u64;
    summary
}

/// How long until the next pass after `summary`. A pass stopped at a
/// missing workspace also asks the orphan workspace rule to run soon: on a
/// busy repository a session removes its checkout every few minutes, so
/// the trim almost never meets a moment with none missing, and waiting
/// [`IDLE_INTERVAL_MS`] after each stop let the op store grow from 4.8 to
/// 7.5 GB in an afternoon (measured 2026-12-14). The safety rule stands:
/// the pass still changes nothing while a workspace is missing.
pub(super) fn next_pass_gap(main_root: &Path, summary: &TrimSummary) -> i64 {
    if summary.rule.skipped.as_deref() == Some(WalkError::WorkspaceMissing.reason()) {
        crate::jj_orphan_workspaces::request_pass_soon(main_root);
        crate::phase_telemetry::add("jj_op_history_orphan_pass_requested", Duration::ZERO);
        MISSING_WORKSPACE_RETRY_MS
    } else if summary.busy() {
        BUSY_INTERVAL_MS
    } else {
        IDLE_INTERVAL_MS
    }
}
