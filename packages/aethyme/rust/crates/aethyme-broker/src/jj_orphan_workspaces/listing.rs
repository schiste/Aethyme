//! Listing the workspaces jj records.

use super::*;

/// Parse [`LIST_TEMPLATE`] output.
pub(crate) fn parse_listing(text: &str) -> Vec<RecordedWorkspace> {
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| match line.split_once('\t') {
            Some((name, root)) => RecordedWorkspace {
                name: name.to_string(),
                root: (!root.is_empty()).then(|| PathBuf::from(root)),
            },
            None => RecordedWorkspace {
                name: line.to_string(),
                root: None,
            },
        })
        .collect()
}

/// List the workspaces of the head view without snapshotting any working
/// copy or merging divergent operations: a read.
pub(crate) fn list_workspaces(main_root: &Path) -> Result<Vec<RecordedWorkspace>, String> {
    let _span = crate::phase_telemetry::span("jj_orphan_workspace_list");
    crate::vcs::run_jj_in_canonical_checkout_within(
        main_root,
        &[
            "--ignore-working-copy",
            "--at-op",
            "@",
            "workspace",
            "list",
            "-T",
            LIST_TEMPLATE,
        ],
        LIST_LIMIT,
    )
    .map(|text| parse_listing(&text))
}

/// A path with its parent resolved (symlinks, `/var` against
/// `/private/var`), so a recorded and a listed spelling compare equal.
pub(super) fn normalized(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => parent
            .canonicalize()
            .map(|parent| parent.join(name))
            .unwrap_or_else(|_| path.to_path_buf()),
        _ => path.to_path_buf(),
    }
}
