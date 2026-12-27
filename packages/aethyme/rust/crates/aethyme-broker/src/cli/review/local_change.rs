//! The change a checkout holds, read from Git.

use super::*;

/// The paths and declarations between a base and one fixed commit.
pub(super) struct LocalChange {
    pub(super) head: String,
    pub(super) paths: Vec<String>,
    pub(super) classification: crate::CommitClassification,
}

/// Read the change from `base` to the checkout's `HEAD`.
///
/// `HEAD` is resolved once and every read names that commit, so a commit made
/// meanwhile cannot mix two changes. `--no-renames` lists a moved file under
/// both its paths, and `-z` keeps unusual names as they are.
pub(super) fn read_local_change(root: &Path, base: &str) -> Result<LocalChange, UsageError> {
    let head = git_output(root, &["rev-parse", "HEAD"])?.trim().to_string();
    let paths = git_output(
        root,
        &[
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            &format!("{base}...{head}"),
        ],
    )?;
    let messages = git_output(
        root,
        &["log", "--format=%B%x00", &format!("{base}..{head}")],
    )?;
    Ok(LocalChange {
        paths: paths
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(String::from)
            .collect(),
        classification: crate::CommitClassification::merge(
            messages
                .split('\0')
                .filter(|message| !message.trim().is_empty())
                .map(crate::parse_classification),
        ),
        head,
    })
}
