//! One live wake per repository. Files remain in place so competing opens
//! cannot lock different inodes. A crash releases the ticket automatically.
use super::*;
use std::io;

pub(super) struct Ticket {
    path: PathBuf,
    born: SystemTime,
    _owner: ExclusiveFileLock,
}

pub(super) fn path(host: &Path, root: &Path) -> io::Result<PathBuf> {
    let run = host.join("run");
    ensure_real_directory(&run)?;
    let dir = run.join("maintenance-v1");
    ensure_real_directory(&dir)?;
    // All callers already have the canonical MAIN checkout, never a session.
    use sha2::{Digest, Sha256};
    let id = Sha256::digest(root.as_os_str().as_encoded_bytes());
    Ok(dir.join(format!("{id:x}.ticket")))
}

pub(super) fn take(path: PathBuf) -> io::Result<Option<Ticket>> {
    let file = open_lock_file_nofollow(&path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::other("invalid maintenance ticket"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(io::Error::other("linked maintenance ticket"));
        }
    }
    let Some(owner) = ExclusiveFileLock::try_acquire(file.try_clone()?)? else {
        return Ok(None);
    };
    file.set_modified(SystemTime::now())?;
    Ok(Some(Ticket {
        born: owner.modified()?,
        path,
        _owner: owner,
    }))
}

/// Only a live lock with a smaller (arrival time, key) is ahead. Never
/// follow symlinks or read an executable path from another repository. A
/// ticket that cannot be read proves no live owner: it is passed over, so one
/// broken file cannot stop every repository.
pub(super) fn ahead(dir: &Path, me: Option<&Ticket>) -> io::Result<bool> {
    for item in std::fs::read_dir(dir)? {
        let item = item?;
        let path = item.path();
        if path.extension().is_none_or(|x| x != "ticket")
            || !item.file_type().is_ok_and(|kind| kind.is_file())
            || me.is_some_and(|t| t.path == path)
        {
            continue;
        }
        let Ok((file, born)) = open_lock_file_nofollow(&path).and_then(|file| {
            let born = file.metadata()?.modified()?;
            Ok((file, born))
        }) else {
            note("ticket_unreadable");
            continue;
        };
        if me.is_some_and(|t| (born, &path) >= (t.born, &t.path)) {
            continue;
        }
        if matches!(ExclusiveFileLock::try_acquire(file), Ok(None)) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn waiting(host: &Path) -> bool {
    ahead(&host.join("run/maintenance-v1"), None).unwrap_or(false)
}
