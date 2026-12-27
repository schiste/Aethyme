//! Holds and pins on a view.

use super::*;

pub(super) fn hold_state(view_path: &Path) -> Result<Option<bool>, ()> {
    let holds = view_path.join("holds");
    match fs::symlink_metadata(&holds) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
        Ok(metadata) if metadata.file_type().is_dir() => {}
        Ok(_) => return Err(()),
    }
    let entries = fs::read_dir(&holds).map_err(|_| ())?;
    let mut has_hold = false;
    let mut has_unknown = false;
    for entry in entries {
        let entry = entry.map_err(|_| ())?;
        let metadata = entry.file_type().map_err(|_| ())?;
        let filename = entry.file_name().to_string_lossy().into_owned();
        let entry_metadata = fs::symlink_metadata(entry.path()).map_err(|_| ())?;
        if !metadata.is_file()
            || metadata.is_symlink()
            || !entry_metadata.file_type().is_file()
            || entry_metadata.len() > 4096
        {
            has_unknown = true;
            continue;
        }
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let bytes = match options.open(entry.path()).and_then(|file| {
            let opened = file.metadata()?;
            if !opened.is_file() || opened.len() != entry_metadata.len() {
                return Err(std::io::Error::other("view hold changed during open"));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if opened.dev() != entry_metadata.dev() || opened.ino() != entry_metadata.ino() {
                    return Err(std::io::Error::other("view hold changed during open"));
                }
            }
            let mut bytes = Vec::new();
            let mut limited = file.take(4097);
            limited.read_to_end(&mut bytes)?;
            if bytes.len() > 4096 {
                return Err(std::io::Error::other("view hold exceeds metadata limit"));
            }
            Ok(bytes)
        }) {
            Ok(bytes) => bytes,
            Err(_) => {
                has_unknown = true;
                continue;
            }
        };
        match serde_json::from_slice::<crate::analysis_view::ViewHold>(&bytes) {
            Ok(hold)
                if !hold.holder.is_empty()
                    && hold.holder.len() <= 200
                    && filename == hold_filename(&hold.holder) =>
            {
                // Even expired holds remain blockers until explicitly released.
                has_hold = true;
            }
            _ => has_unknown = true,
        }
    }
    if has_unknown {
        Err(())
    } else {
        Ok(has_hold.then_some(true))
    }
}

pub(super) fn hold_filename(holder: &str) -> String {
    let digest = format!("{:x}", Sha256::digest(holder.as_bytes()));
    format!("{}.json", &digest[..32])
}

#[cfg(unix)]
pub(super) fn open_and_lock_view_pin(path: &Path, item: &FileItem) -> Result<File, ViewBlock> {
    let before = fs::symlink_metadata(path).map_err(|_| ViewBlock::Unclassified)?;
    if !before.file_type().is_file() {
        return Err(ViewBlock::Unclassified);
    }
    let (before_digest, before_bytes) = hash_file(path).map_err(|_| ViewBlock::Unclassified)?;
    if before_digest != item.sha256 || before_bytes != item.bytes {
        return Err(ViewBlock::Unclassified);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(path).map_err(|_| ViewBlock::Unclassified)?;
    let opened = file.metadata().map_err(|_| ViewBlock::Unclassified)?;
    if !opened.is_file() || opened.len() != before.len() {
        return Err(ViewBlock::Unclassified);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if opened.dev() != before.dev() || opened.ino() != before.ino() {
            return Err(ViewBlock::Unclassified);
        }
    }
    match file.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Err(ViewBlock::Busy),
        Err(std::fs::TryLockError::Error(_)) => return Err(ViewBlock::Unclassified),
    }
    file.rewind().map_err(|_| ViewBlock::Unclassified)?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|_| ViewBlock::Unclassified)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    if format!("sha256:{:x}", hash.finalize()) != item.sha256 {
        return Err(ViewBlock::Unclassified);
    }
    Ok(file)
}

#[cfg(not(unix))]
pub(super) fn open_and_lock_view_pin(_path: &Path, _item: &FileItem) -> Result<File, ViewBlock> {
    Err(ViewBlock::Unclassified)
}
