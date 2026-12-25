//! Which configuration was read, and why.

use super::*;

/// The config text the run reads `[cleanup]` from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CleanupConfigSource {
    /// The primary checkout's working copy, read afresh by each reader.
    WorkingCopy,
    /// The default branch as last fetched: its config as TOML text (`None`
    /// when it holds no config file), and a label for messages.
    DefaultBranch {
        text: Option<String>,
        label: PathBuf,
    },
}

/// One working-copy config file as the resolution saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileStamp {
    pub(super) len: u64,
    pub(super) modified: Option<SystemTime>,
    /// Its blob id with Git's filters for its path applied.
    pub(super) blob: String,
}

/// One resolution and why it came out that way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CleanupConfigResolution {
    pub(crate) source: CleanupConfigSource,
    /// `default_branch`, or why the working copy was kept: `same`,
    /// `no_default_branch`, `default_branch_unreadable`, `head_unreadable`,
    /// `git_timeout`, `working_copy_not_regular_file`,
    /// `working_copy_unverifiable`, `local_edit`, `diverged` or
    /// `default_branch_unparsable`.
    pub(crate) reason: &'static str,
    /// The default branch was seen to hold a different config than `HEAD`.
    pub(crate) default_differs: bool,
    /// The fetched default branch (`origin/main`), when one was found.
    pub(crate) default_ref: Option<String>,
    pub(crate) default_commit: Option<String>,
    /// The working copy's config files (every format twin, `None` when
    /// absent) when the default branch is read, so a later change is seen.
    pub(crate) working_stamps: Vec<Option<FileStamp>>,
}

impl CleanupConfigResolution {
    pub(super) fn working_copy(reason: &'static str) -> Self {
        Self {
            source: CleanupConfigSource::WorkingCopy,
            reason,
            default_differs: false,
            default_ref: None,
            default_commit: None,
            working_stamps: Vec::new(),
        }
    }

    /// Whether the run reads the default branch.
    pub(crate) fn uses_default_branch(&self) -> bool {
        matches!(self.source, CleanupConfigSource::DefaultBranch { .. })
    }

    /// The phase counter naming this resolution's source and reason.
    pub(crate) fn counter(&self) -> &'static str {
        if self.uses_default_branch() {
            return "cleanup_config_source_default_branch";
        }
        match self.reason {
            "same" => "cleanup_config_source_working_copy_same",
            "no_default_branch" => "cleanup_config_source_working_copy_no_default_branch",
            "default_branch_unreadable" => {
                "cleanup_config_source_working_copy_default_branch_unreadable"
            }
            "head_unreadable" => "cleanup_config_source_working_copy_head_unreadable",
            "git_timeout" => "cleanup_config_source_working_copy_git_timeout",
            "working_copy_not_regular_file" => {
                "cleanup_config_source_working_copy_working_copy_not_regular_file"
            }
            "working_copy_unverifiable" => {
                "cleanup_config_source_working_copy_working_copy_unverifiable"
            }
            "local_edit" => "cleanup_config_source_working_copy_local_edit",
            "diverged" => "cleanup_config_source_working_copy_diverged",
            "default_branch_unparsable" => {
                "cleanup_config_source_working_copy_default_branch_unparsable"
            }
            _ => "cleanup_config_source_working_copy_other",
        }
    }
}
