//! Publishing one file without replacing another.

use super::*;

/// Publish without replacing an existing name. The fixed scratch file is
/// serialized by the persistent installer lock. A crash after hard-linking but
/// before unlinking scratch is adopted only with exact bytes and inode proof.
pub(super) fn publish(path: &Path, bytes: &[u8], root: &Path, uid: u32) -> io::Result<bool> {
    publish_with_hook(path, bytes, root, uid, || Ok(()))
}

pub(super) fn publish_with_hook(
    path: &Path,
    bytes: &[u8],
    root: &Path,
    uid: u32,
    after_link: impl FnOnce() -> io::Result<()>,
) -> io::Result<bool> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(invalid("service content exceeds the file budget"));
    }
    let scratch = root.join(SCRATCH);
    if let Some((old, metadata)) = existing(path, uid)? {
        if old != bytes {
            return Err(invalid("service file differs; refusing to overwrite it"));
        }
        if metadata.nlink() == 2 {
            let (pending, proof) = existing(&scratch, uid)?
                .ok_or_else(|| invalid("service hard link has no scratch recovery proof"))?;
            if proof.nlink() != 2
                || proof.dev() != metadata.dev()
                || proof.ino() != metadata.ino()
                || pending != bytes
            {
                return Err(invalid(
                    "service hard link does not match the exact scratch proof",
                ));
            }
            if let Some(parent) = path.parent() {
                File::open(parent)?.sync_all()?;
            }
            fs::remove_file(&scratch)?;
            File::open(root)?.sync_all()?;
        }
        return Ok(false);
    }
    let mut pending = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(&scratch)?;
    private_file(&pending.metadata()?, uid, 1)?;
    pending.set_len(0)?;
    pending.rewind()?;
    pending.write_all(bytes)?;
    pending.sync_all()?;
    // hard_link refuses an existing destination, including a symlink. Never
    // replace a differing unit even if another actor created it after our read.
    fs::hard_link(&scratch, path)?;
    if let Some(parent) = path.parent() {
        File::open(parent)?.sync_all()?;
    }
    after_link()?;
    fs::remove_file(&scratch)?;
    File::open(root)?.sync_all()?;
    Ok(true)
}
