//! Claiming a counter before Git runs.

use super::*;

/// The claim file for one published counter of one worktree.
pub(super) fn claim_name(key: &str, token: &str) -> String {
    format!("{key}.{}", token.replace(':', "."))
}

pub(crate) fn claim_path(directory: &Path, observed: &Observed) -> PathBuf {
    directory
        .join(CLAIMS)
        .join(claim_name(&observed.key, &observed.token))
}

/// Say "an answer may be stored against this counter" before asking Git.
/// The watcher moves a counter on a change only when the claim for it
/// exists; see [`Core::flush`]. False when the claim could not be made,
/// and the caller must then not store its answer.
///
/// One file per counter, created and never rewritten: two commands that
/// observed the same counter share it, and a slow command claiming an
/// older counter cannot hide a newer command's claim. Whoever created the
/// file, it existed before this command asks Git.
pub(crate) fn claim(directory: &Path, observed: &Observed) -> bool {
    let path = claim_path(directory, observed);
    let create = || {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
    };
    let created = create().or_else(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            fs::create_dir_all(directory.join(CLAIMS))?;
            create()
        } else {
            Err(error)
        }
    });
    match created {
        Ok(_) => true,
        Err(error) => error.kind() == io::ErrorKind::AlreadyExists,
    }
}
