//! Which repository a process works in.

use std::path::{Path, PathBuf};

/// The main checkout of the repository around `path`, also from one of its
/// linked worktrees. Reads files only.
pub(crate) fn repository(path: &Path) -> Option<PathBuf> {
    let checkout = path.ancestors().find(|dir| dir.join(".git").exists())?;
    let git = checkout.join(".git");
    if git.is_dir() {
        return Some(checkout.to_path_buf());
    }
    // `gitdir: <main>/.git/worktrees/<name>`
    let text = std::fs::read_to_string(git).ok()?;
    let target = checkout.join(text.strip_prefix("gitdir:")?.trim());
    let common = target
        .ancestors()
        .find(|dir| dir.file_name().is_some_and(|name| name == ".git"));
    Some(
        common
            .and_then(Path::parent)
            .unwrap_or(checkout)
            .to_path_buf(),
    )
}

/// The directory `pid` works in.
#[cfg(target_os = "macos")]
pub(super) fn working_directory(pid: i64) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;
    let pid = libc::c_int::try_from(pid).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::proc_vnodepathinfo>::zeroed();
    let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_vnodepathinfo>()).ok()?;
    // SAFETY: `info` is a writable buffer of exactly `size` bytes, and
    // proc_pidinfo writes at most `size` bytes into it.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // SAFETY: zero-initialized, then fully written; integers and bytes only.
    let info = unsafe { info.assume_init() };
    let bytes: Vec<u8> = info
        .pvi_cdir
        .vip_path
        .iter()
        .flatten()
        .map(|byte| byte.to_ne_bytes()[0])
        .take_while(|byte| *byte != 0)
        .collect();
    (!bytes.is_empty()).then(|| PathBuf::from(std::ffi::OsStr::from_bytes(&bytes)))
}

#[cfg(not(target_os = "macos"))]
pub(super) fn working_directory(pid: i64) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}
