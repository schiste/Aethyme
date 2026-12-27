//! The advisory shown before a new session starts.

use super::*;

/// Return the one-time advisory shown before a new session is created when
/// this broker binary predates correctness changes already on local `main`.
///
/// This is intentionally separate from [`inspect_version`]. Doctor compares
/// a binary with the integration tip and is useful for a full installation
/// diagnosis; session start needs a cheaper, non-blocking check against the
/// enrolled checkout's `main`, and must not treat unrelated source drift as a
/// correctness risk. A missing local `main`, an unresolvable build revision,
/// or unrelated history is inconclusive and therefore silent.
pub(crate) fn broker_start_warning(main_root: &Path) -> Option<String> {
    broker_start_warning_with_binary(main_root, current_binary_build())
}

pub(super) fn broker_start_warning_with_binary(
    main_root: &Path,
    binary: BinaryBuild,
) -> Option<String> {
    if !is_aethyme_source_checkout(main_root) {
        return None;
    }
    let repo = GitRepo::discover(main_root).ok()?;
    let main = repo.resolve_ref("refs/heads/main")?;
    let binary_commit = resolve_binary_commit(&repo, &binary)?;
    if binary_commit == main || !repo.is_ancestor(&binary_commit, &main) {
        return None;
    }

    let mut changed = repo
        .changed_between(&binary_commit, &main)
        .ok()?
        .into_iter()
        .filter(|path| BROKER_CORRECTNESS_PATHS.iter().any(|p| path.starts_with(p)))
        .collect::<Vec<_>>();
    if changed.is_empty() {
        return None;
    }
    changed.sort();
    changed.dedup();

    let binary_label = binary_label(&binary);
    Some(format!(
        concat!(
            "installed broker build {} ({}) predates main {}; newer ",
            "broker correctness changes affect {}; this is advisory and the session will ",
            "continue, but reinstall Aethyme before relying on broker operations",
        ),
        binary_label,
        binary_commit,
        main,
        changed.join(", ")
    ))
}
