//! Which checkout is this, answered from its own files.
//!
//! `rev-parse --show-toplevel` and `--git-common-dir` were the only Git
//! children a repeated prompt hook still started (four on 2026-12-22, about
//! 27 ms of a 47 ms hook). For the root of an ordinary checkout both answers
//! are written down: its `.git` entry, that Git directory, and the common
//! directory's `config`. [`from_files`] answers only when every one of them
//! has the plain shape; any doubt is a named reason, counted, and the caller
//! asks Git as before. A path below the root is always left to Git.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Set by a command that wants these answers, once, before it looks at a
/// repository. Only the prompt, pre-tool and stop hooks and `aethyme
/// knowledge` do: they are waited for and neither remove a checkout nor close
/// a session. Every other command asks Git.
pub static CHECKOUT_IDENTITY_FROM_FILES: AtomicBool = AtomicBool::new(false);

/// The two answers, in the form Git gives them: physical, absolute paths.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct CheckoutIdentity {
    pub(crate) root: PathBuf,
    pub(crate) common_dir: PathBuf,
}

/// The identity of the checkout whose root is `path`, or `None` to ask Git,
/// which is every time unless [`CHECKOUT_IDENTITY_FROM_FILES`] is set.
/// Counted under `git_checkout_identity` as `answered` or by reason.
pub(crate) fn from_files(path: &Path) -> Option<CheckoutIdentity> {
    if !CHECKOUT_IDENTITY_FROM_FILES.load(Ordering::Relaxed) {
        return None;
    }
    let started = std::time::Instant::now();
    let outcome = prove(path);
    let key = outcome.as_ref().err().copied().unwrap_or("answered");
    crate::phase_telemetry::add_keyed("git_checkout_identity", key, started.elapsed());
    outcome.ok()
}

#[cfg(not(unix))]
fn prove(_path: &Path) -> Result<CheckoutIdentity, &'static str> {
    Err("platform")
}

#[cfg(unix)]
fn prove(path: &Path) -> Result<CheckoutIdentity, &'static str> {
    use std::os::unix::fs::MetadataExt;

    crate::git_read::preconditions().map_err(|reason| reason.as_str())?;
    let root = path.canonicalize().map_err(|_| "path")?;
    // `core.precomposeUnicode` lets Git spell a non-ASCII path differently.
    if !root.to_str().is_some_and(str::is_ascii) {
        return Err("path");
    }
    let entry = std::fs::symlink_metadata(root.join(".git")).map_err(|_| "not_root")?;
    let (git_dir, common_dir) = if entry.is_file() {
        crate::git::GitRepo::registered_worktree_dirs(&root).ok_or("registration")?
    } else if entry.is_dir() && !root.join(".git/commondir").exists() {
        (root.join(".git"), root.join(".git"))
    } else {
        return Err("git_entry");
    };
    // Git refuses a checkout another user owns unless configuration allows
    // it, and has its own rule for root.
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    let user = unsafe { libc::geteuid() };
    let owned = |path: &Path| std::fs::metadata(path).is_ok_and(|found| found.uid() == user);
    if user == 0 || entry.uid() != user || !owned(&root) || !owned(&git_dir) {
        return Err("ownership");
    }
    let head = std::fs::symlink_metadata(git_dir.join("HEAD"))
        .ok()
        .filter(|head| head.is_file() && head.len() <= 4096)
        .and_then(|_| std::fs::read_to_string(git_dir.join("HEAD")).ok());
    let head_names_a_commit = head.is_some_and(|head| {
        let head = head.trim_end();
        head.starts_with("ref: refs/")
            || (head.len() == 40 && head.bytes().all(|byte| byte.is_ascii_hexdigit()))
    });
    if !head_names_a_commit
        || !common_dir.join("objects").is_dir()
        || !common_dir.join("refs").is_dir()
    {
        return Err("git_dir");
    }
    // A per-worktree configuration file can move the top level.
    let config = std::fs::read_to_string(common_dir.join("config")).map_err(|_| "config")?;
    if std::fs::symlink_metadata(git_dir.join("config.worktree")).is_ok()
        || !config_keeps_the_layout(&config)
    {
        return Err("config");
    }
    Ok(CheckoutIdentity { root, common_dir })
}

/// Whether a repository's own `config` leaves its checkout where its files
/// say: no `core.worktree`, not bare, and only a format and extensions that
/// do not affect discovery. Git reads these keys from this file alone,
/// without following includes. Syntax this does not read plainly is a no.
fn config_keeps_the_layout(config: &str) -> bool {
    let mut section = String::new();
    config.lines().map(str::trim).all(|line| {
        if line.is_empty() || line.starts_with(['#', ';']) {
            return true;
        }
        if line.starts_with('[') {
            section = line.to_ascii_lowercase();
            return line.ends_with(']');
        }
        if line.ends_with('\\') {
            return false;
        }
        let (key, value) = line.split_once('=').unwrap_or((line, "true"));
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        match (section.as_str(), key.as_str()) {
            ("[core]", "worktree") => false,
            ("[core]", "bare") => value.eq_ignore_ascii_case("false"),
            ("[core]", "repositoryformatversion") => matches!(value, "0" | "1"),
            ("[extensions]", key) => matches!(
                key,
                "relativeworktrees" | "worktreeconfig" | "partialclone" | "preciousobjects"
            ),
            _ => true,
        }
    })
}

#[cfg(all(test, unix))]
mod tests;
