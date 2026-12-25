//! Verifying that the snapshot holds the work.

use super::*;

/// The snapshot tree is the working tree: the private index (which wrote the
/// snapshot) agrees with the files on disk, tracked and untracked, and the
/// commit holds that tree. Any difference refuses.
pub(super) fn verify(ctx: &Ctx<'_>, snapshot: &Snapshot) -> Outcome<()> {
    let _span = crate::phase_telemetry::span("main_checkout_rescue_verify");
    let unverified = |what: String| Refusal::new("snapshot_unverified", what);
    let written = ctx.text(&["write-tree"], Some(&snapshot.index))?;
    let committed = ctx.text(
        &["rev-parse", &format!("{}^{{tree}}", snapshot.commit)],
        None,
    )?;
    if written != snapshot.tree || committed != snapshot.tree {
        return Err(unverified(format!(
            "the snapshot commit holds tree {committed}, not the working tree {written}"
        )));
    }
    // Refresh the private index's stat data (a modified file stays reported),
    // then compare it with the files on disk.
    ctx.call(
        &["update-index", "-q", "--refresh"],
        Some(&snapshot.index),
        None,
        true,
        &[],
    )?;
    let differing = ctx.bytes(
        &[
            "diff-files",
            "--ignore-submodules=none",
            "--name-only",
            "-z",
        ],
        Some(&snapshot.index),
        None,
        true,
    )?;
    let differing = nul_paths(&differing);
    if !differing.is_empty() {
        return Err(unverified(format!(
            "{} tracked path(s) differ from the snapshot: {}",
            differing.len(),
            differing
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    let others = ctx.bytes(
        &["ls-files", "--others", "--exclude-standard", "-z"],
        Some(&snapshot.index),
        None,
        true,
    )?;
    let unsaved: Vec<String> = nul_paths(&others)
        .into_iter()
        .filter(|path| !is_runtime_untracked(path))
        .collect();
    if !unsaved.is_empty() {
        return Err(unverified(format!(
            "{} untracked path(s) are not in the snapshot: {}",
            unsaved.len(),
            unsaved
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    Ok(())
}
