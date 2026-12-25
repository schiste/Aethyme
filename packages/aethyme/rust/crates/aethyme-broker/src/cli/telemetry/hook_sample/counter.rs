//! Where a compact hook row goes, and which invocations write one. Both are
//! answered from files: a hook on every tool call starts no Git child and
//! opens no broker state for them.

use std::io::{Seek as _, Write as _};
use std::path::{Path, PathBuf};

/// The main checkout of the repository around `cwd`, only when it already
/// has a real `.aethyme/logs` directory.
pub(super) fn recording_checkout(cwd: &Path) -> Option<PathBuf> {
    let cwd = cwd.canonicalize().ok()?;
    let root = cwd.ancestors().find(|path| path.join(".git").exists())?;
    let main = if root.join(".git").is_dir() {
        root.to_path_buf()
    } else {
        let common = crate::git::GitRepo::registered_worktree_common_dir(root)?;
        common.parent()?.to_path_buf()
    };
    (main.join(".aethyme/logs").is_dir()
        && crate::gc::metrics_trim::metrics_directories_are_real(&main))
    .then_some(main)
}

/// Whether this is the `rate`th invocation of `event` since the last one that
/// was. Each appends one byte and reads where it landed, so concurrent hooks
/// get distinct positions. Any failure means no row.
pub(super) fn tick(main_root: &Path, event: &str, rate: u64) -> bool {
    if rate <= 1 {
        return true;
    }
    let run = main_root.join(".aethyme/run");
    // Ignored: an existing directory is the usual case.
    drop(std::fs::create_dir(&run));
    if !std::fs::symlink_metadata(&run).is_ok_and(|found| found.is_dir()) {
        return false;
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let Ok(mut file) = options.open(run.join(format!("hook-sample.{event}"))) else {
        return false;
    };
    if file.write_all(b".").is_err() {
        return false;
    }
    let Ok(position) = file.stream_position() else {
        return false;
    };
    // Start over now and then, on a multiple of the rate.
    if position >= rate * 1_000 {
        drop(file.set_len(0));
    }
    position.is_multiple_of(rate)
}
