//! Running jj in the canonical checkout.

use super::*;

/// Administrative commands in the canonical checkout must not turn its
/// untracked files into JJ working-copy changes or Git intent-to-add entries.
/// Keep normal snapshot behavior when a command runs inside an agent workspace.
pub(crate) fn run_jj_in_canonical_checkout(
    repository_root: &Path,
    args: &[&str],
) -> Result<String, String> {
    let mut command_args = vec!["--config", "snapshot.auto-track=none()"];
    command_args.extend_from_slice(args);
    run_jj(repository_root, &command_args)
}

pub(crate) fn run_jj(repository_root: &Path, args: &[&str]) -> Result<String, String> {
    run_jj_within(repository_root, args, Duration::from_secs(10 * 60))
}

/// [`run_jj_in_canonical_checkout`] with its own time limit.
pub(crate) fn run_jj_in_canonical_checkout_within(
    repository_root: &Path,
    args: &[&str],
    limit: Duration,
) -> Result<String, String> {
    let mut command_args = vec!["--config", "snapshot.auto-track=none()"];
    command_args.extend_from_slice(args);
    run_jj_within(repository_root, &command_args, limit)
}

/// A read of what JJ last recorded, for use right after a JJ command that
/// took this checkout's snapshot. Without the flag each read in a colocated
/// workspace snapshots, imports and exports again, and the export opens every
/// linked worktree of the repository under JJ's own lock.
pub(crate) fn run_jj_as_recorded(workspace: &Path, args: &[&str]) -> Result<String, String> {
    let mut recorded = vec!["--ignore-working-copy"];
    recorded.extend(args);
    run_jj(workspace, &recorded)
}
