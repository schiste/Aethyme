//! Validation for the appointed Local controller's local Git publication
//! endpoint. A receiver must be the bare repository itself: Git otherwise
//! discovers a parent repository and may update an ordinary checkout when
//! `receive.denyCurrentBranch=updateInstead` is configured.
//!
//! This module provides read-only repository-layout checks. A successful check
//! does not authorize publication; callers must apply their own policy and
//! revalidate immediately before performing a publication action.

use super::ControllerError;
use crate::bounded_output::{LimitedOutput, output_limited};
use crate::git::git_command;
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

mod identity;
mod probe;
#[cfg(all(test, unix))]
mod tests;

use identity::FileIdentity;
#[cfg(unix)]
use identity::file_identity;
#[cfg(not(unix))]
use identity::file_identity;
#[cfg(all(test, unix))]
use probe::null_config_path;
use probe::rejected;
use probe::single_bare_worktree_record;
use probe::trusted_git_probe;

const PROBE_BUDGET: Duration = Duration::from_secs(4);

const MAX_PROBE_STREAM_BYTES: usize = 4 * 1024;

/// Read-only observation of a bare Git endpoint's path and filesystem
/// identity. This value does not grant publication authority. Recheck it
/// immediately before publication to detect ordinary replacement of the
/// directory; this does not lock out a trusted host process that races Git or
/// changes repository configuration after the final check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BareDestination {
    requested_path: PathBuf,
    path: PathBuf,
    identity: FileIdentity,
}

impl BareDestination {
    /// Return the canonical endpoint path observed by the checker.
    ///
    /// The returned path is informational and does not authorize its use as a
    /// publication destination.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Re-run the bounded read-only probes and reject a path changed since the
    /// endpoint was checked.
    ///
    /// Success reports that the endpoint still matches the recorded layout
    /// and filesystem identity at check time. It does not authorize
    /// publication or prevent later changes.
    pub fn revalidate(&self) -> Result<(), ControllerError> {
        // Keep checking the original path the caller will use for the
        // publication URL. Rechecking only the canonical path would miss an
        // ancestor symlink retargeting to another receiver.
        let current = validate_path(&self.requested_path)?;
        if current.path != self.path || current.identity != self.identity {
            return Err(rejected("endpoint changed after it was verified"));
        }
        Ok(())
    }
}

/// Accept only an absolute local filesystem path whose canonical directory is
/// itself Git's bare git-dir, with no linked worktrees. Git is invoked through
/// the broker's trusted binary, with inherited environment and global/system
/// configuration removed, a finite output cap and a short deadline.
/// Check that `raw` names an absolute path to an exact bare Git repository
/// root with no linked worktrees.
///
/// This bounded read-only check is suitable for validating repository layout;
/// it does not grant publication authority. Call [`BareDestination::revalidate`]
/// immediately before any operation that depends on the observed path.
pub fn validate_endpoint(raw: &str) -> Result<BareDestination, ControllerError> {
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err(rejected("endpoint must be an absolute local path"));
    }
    validate_path(path)
}

fn validate_path(path: &Path) -> Result<BareDestination, ControllerError> {
    if !path.is_absolute() {
        return Err(rejected("endpoint must be an absolute local path"));
    }

    // Remove a trailing separator when lstat'ing the final component; on
    // Unix, `symlink_metadata("link/")` follows the link instead of exposing
    // it as a symlink.
    let final_component = path
        .file_name()
        .ok_or_else(|| rejected("endpoint must name a repository directory"))?;
    let lstat_path = path
        .parent()
        .unwrap_or_else(|| Path::new("/"))
        .join(final_component);
    let link_metadata = fs::symlink_metadata(&lstat_path)
        .map_err(|error| rejected(format!("cannot inspect endpoint: {error}")))?;
    if link_metadata.file_type().is_symlink() {
        return Err(rejected("endpoint directory must not be a symlink"));
    }

    let canonical = path
        .canonicalize()
        .map_err(|error| rejected(format!("cannot resolve endpoint: {error}")))?;
    if !canonical.is_absolute() {
        return Err(rejected("canonical endpoint is not absolute"));
    }
    let metadata = fs::metadata(&canonical)
        .map_err(|error| rejected(format!("cannot inspect canonical endpoint: {error}")))?;
    if !metadata.is_dir() {
        return Err(rejected("endpoint is not a directory"));
    }
    let identity = file_identity(&metadata)?;

    let output = trusted_git_probe(
        &canonical,
        &["rev-parse", "--is-bare-repository", "--absolute-git-dir"],
        "repository endpoint probe",
    )?;

    let stdout = String::from_utf8(output.stdout)
        .map_err(|_| rejected("Git endpoint probe returned non-UTF-8 output"))?;
    let mut lines = stdout.lines();
    let is_bare = lines.next() == Some("true");
    let reported_git_dir = lines
        .next()
        .ok_or_else(|| rejected("Git endpoint probe omitted the git-dir"))?;
    if lines.next().is_some() {
        return Err(rejected("Git endpoint probe returned unexpected output"));
    }
    if !is_bare {
        return Err(rejected("endpoint is not a bare Git repository"));
    }

    let reported_git_dir = PathBuf::from(reported_git_dir);
    if !reported_git_dir.is_absolute() {
        return Err(rejected("Git reported a non-absolute git-dir"));
    }
    let canonical_git_dir = reported_git_dir
        .canonicalize()
        .map_err(|error| rejected(format!("cannot resolve Git's reported git-dir: {error}")))?;
    if canonical_git_dir != canonical {
        return Err(rejected(
            "endpoint resolves through Git parent discovery or a separate git-dir",
        ));
    }

    let worktrees = trusted_git_probe(
        &canonical,
        &["worktree", "list", "--porcelain", "-z"],
        "bare endpoint worktree inventory",
    )?;
    if worktrees.stdout != single_bare_worktree_record(&canonical)? {
        return Err(rejected(
            "bare endpoint has linked worktrees or an unexpected worktree inventory",
        ));
    }

    // Catch ordinary replacement while Git was inspecting the path. The
    // caller rechecks the same identity immediately before publication.
    let after = fs::symlink_metadata(&canonical)
        .map_err(|error| rejected(format!("endpoint changed during verification: {error}")))?;
    if !after.is_dir() || after.file_type().is_symlink() || file_identity(&after)? != identity {
        return Err(rejected("endpoint changed during verification"));
    }

    Ok(BareDestination {
        requested_path: path.to_path_buf(),
        path: canonical,
        identity,
    })
}
