//! Path text, checkout keys and marker nonces.

use super::*;

pub(super) fn path_exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub(super) fn path_text(path: &Path) -> io::Result<String> {
    path.to_str().map(str::to_owned).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "artifact-use root path is not representable as UTF-8",
        )
    })
}

pub(super) fn checkout_key(checkout_root: &Path) -> io::Result<String> {
    let root = checkout_root.as_os_str().as_encoded_bytes();
    let mut digest = Sha256::new();
    digest.update(b"aethyme-artifact-use-v1\0");
    digest.update(root);
    Ok(format!("{:x}", digest.finalize()))
}

pub(super) fn next_nonce() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = NEXT_MARKER_NONCE.fetch_add(1, Ordering::Relaxed);
    format!("{:08x}-{now:032x}-{sequence:016x}", std::process::id())
}
