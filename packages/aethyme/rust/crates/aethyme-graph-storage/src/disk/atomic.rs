//! Whole-file writes that a reader sees entirely or not at all.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// Write `bytes` to `target` atomically by writing to a sibling
/// tempfile first and then renaming.
///
/// The tempfile sits next to the target (not in the system temp
/// dir) so the rename is guaranteed to be within the same
/// filesystem — `fs::rename` is only atomic across same-filesystem
/// renames on POSIX.
pub(crate) fn atomic_write(repo_root: &Path, target: &Path, bytes: &[u8]) -> io::Result<()> {
    atomic_write_if(repo_root, target, bytes, crate::ensure_isolated_graph_write)
}

/// Decides whether a checkout may be written.
pub(crate) type WriteGuard = fn(&Path) -> io::Result<()>;

/// `atomic_write` for a caller with its own rule. The rule runs before the
/// first write and again just before the rename.
pub(crate) fn atomic_write_if(
    repo_root: &Path,
    target: &Path,
    bytes: &[u8],
    guard: WriteGuard,
) -> io::Result<()> {
    guard(repo_root)?;
    crate::write_guard::ensure_output_path(repo_root, target)?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    crate::write_guard::ensure_output_path(repo_root, target)?;
    let pid = std::process::id();
    // Use a deterministic-but-collision-resistant tmp name. The
    // file path + PID is sufficient: two indexers writing the
    // same target file is itself a bug.
    let mut tmp = target.as_os_str().to_owned();
    tmp.push(format!(".tmp.{pid}"));
    let tmp = PathBuf::from(tmp);
    {
        crate::write_guard::ensure_output_path(repo_root, &tmp)?;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    guard(repo_root)?;
    crate::write_guard::ensure_output_path(repo_root, target)?;
    fs::rename(&tmp, target)
}

pub(super) fn read_file(target: &Path) -> io::Result<Vec<u8>> {
    let mut f = fs::File::open(target)?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes)?;
    Ok(bytes)
}
