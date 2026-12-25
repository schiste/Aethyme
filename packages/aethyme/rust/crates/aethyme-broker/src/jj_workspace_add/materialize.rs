//! Step 3 of a workspace add, with a span for each part of it.

use std::path::Path;
use std::time::Duration;

use crate::vcs::run_jj;

/// The parts of `jj sparse reset` that JJ's lock trace tells apart
/// ([`crate::jj_lock_phases`]), and the name each gets inside this step.
/// What is left of `jj_materialize_sparse_reset` is JJ's own work.
const TRACED: [(&str, &str); 2] = [
    ("jj_git_lock_wait", "jj_materialize_git_lock_wait"),
    ("jj_git_sync", "jj_materialize_git_sync"),
];

/// Check out the whole tree. Until this returns, Git sees every file as
/// deleted there; on failure the caller rolls the checkout back.
pub(super) fn write_files(workspace: &Path, revision: &str) -> Result<(), String> {
    let _span = crate::phase_telemetry::span("jj_workspace_materialize");
    let before = traced_micros();
    {
        let _span = crate::phase_telemetry::span("jj_materialize_sparse_reset");
        run_jj(workspace, &["sparse", "reset"])?;
    }
    for ((_, name), (before, after)) in TRACED.iter().zip(before.into_iter().zip(traced_micros())) {
        if after > before {
            crate::phase_telemetry::add(*name, Duration::from_micros(after - before));
        }
    }
    let parent = {
        let _span = crate::phase_telemetry::span("jj_materialize_parent_check");
        run_jj(
            workspace,
            &[
                "--ignore-working-copy",
                "log",
                "-r",
                "@-",
                "--no-graph",
                "-T",
                "commit_id",
            ],
        )?
    };
    if parent.trim() == revision {
        Ok(())
    } else {
        Err(format!(
            "the new JJ workspace is on {}, not on its base {revision}",
            parent.trim()
        ))
    }
}

/// What this command has recorded so far for each of [`TRACED`].
fn traced_micros() -> [u64; 2] {
    let totals = crate::phase_telemetry::active()
        .map(|recorder| recorder.totals_micros())
        .unwrap_or_default();
    TRACED.map(|(total, _)| totals.get(total).copied().unwrap_or(0))
}
