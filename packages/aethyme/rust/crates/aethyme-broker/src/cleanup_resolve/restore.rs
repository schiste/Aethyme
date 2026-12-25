//! Restore a retired checkout from its recovery archive, so that reusing a
//! session whose checkout was archived and removed brings back the same
//! tree: the commits (from the archive's bundle when the branch no longer
//! holds them), the staged and the unstaged changes, the untracked files and
//! the protected ignored files, each checked against the manifest.
//!
//! The archive is verified as a whole first (every listed part present with
//! its size and SHA-256, nothing unlisted). The checkout is created by Git at
//! the archived HEAD on the session branch, the patches are applied with
//! `git apply`, and the files are copied with their permission bits (links
//! as links) and read back against their recorded SHA-256. Anything that
//! fails removes the half-made checkout again and leaves the archive as it
//! was, so a failed restore loses nothing and can be retried.
//!
//! The checkout is built at a sibling staging path
//! (`.<name>.aethyme-restoring`) and moved into place with `git worktree
//! move` only once complete, so the session's path never holds a partial
//! tree. A marker beside it (`.<name>.aethyme-restore-incomplete`) is
//! written first and removed only when the restore completed or its
//! staging checkout was removed again: while it is there, `start --reuse`
//! refuses to adopt anything at the path.
//!
//! Not restored: directory modes, modification times, hard links (each
//! linked file comes back as its own copy) and extended attributes.

use super::*;

mod archive;
mod files;
mod paths;

pub(crate) use archive::restore_recovery_archive;
use files::git_in;
use files::os;
use files::restore_file;
pub(crate) use paths::ArchiveRestore;
pub(crate) use paths::restore_incomplete;
pub(crate) use paths::restore_incomplete_marker;
pub(crate) use paths::restore_staging_path;

#[cfg(test)]
thread_local! {
    /// Test hooks: fail right after the staging checkout is created, and
    /// make removing it fail.
    pub(crate) static FAIL_AFTER_ADD_FOR_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static FAIL_UNDO_FOR_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
