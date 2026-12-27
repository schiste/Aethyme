//! Hashing a service binary while verifying its identity.

use super::*;

pub(crate) fn binary_digest(path: &Path) -> io::Result<String> {
    binary_digest_with_hook_inner(path, || Ok(()))
}

fn binary_digest_with_hook_inner(
    path: &Path,
    after_open: impl FnOnce() -> io::Result<()>,
) -> io::Result<String> {
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    let before = file.metadata()?;
    if !before.is_file() || before.mode() & 0o111 == 0 {
        return Err(invalid(
            "service identity requires an executable regular file",
        ));
    }
    if before.len() > MAX_BINARY_BYTES {
        return Err(invalid("service executable exceeds the identity budget"));
    }
    after_open()?;
    let mut hash = Sha256::new();
    let mut read = (&file).take(MAX_BINARY_BYTES + 1);
    let mut bytes = [0; 64 * 1024];
    let mut total = 0;
    loop {
        let size = read.read(&mut bytes)?;
        if size == 0 {
            break;
        }
        total += size as u64;
        if total > MAX_BINARY_BYTES {
            return Err(invalid(
                "service executable grew beyond the identity budget",
            ));
        }
        hash.update(&bytes[..size]);
    }
    let after = file.metadata()?;
    let named = std::fs::symlink_metadata(path)?;
    if total != before.len() || !same_identity(&before, &after) || !same_identity(&after, &named) {
        return Err(invalid(
            "service executable changed during identity verification",
        ));
    }
    Ok(format!("{:x}", hash.finalize()))
}

#[cfg(test)]
pub(crate) fn binary_digest_with_hook(
    path: &Path,
    after_open: impl FnOnce() -> io::Result<()>,
) -> io::Result<String> {
    binary_digest_with_hook_inner(path, after_open)
}
