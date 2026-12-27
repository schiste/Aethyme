//! Checking installed files and their directories.

use super::*;

pub(super) fn hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

pub(crate) fn checked_file(path: &Path, uid: u32) -> io::Result<Vec<u8>> {
    let (bytes, metadata) = existing(path, uid)?
        .ok_or_else(|| invalid("service file is missing; inspect installation first"))?;
    if metadata.nlink() != 1 {
        return Err(invalid("service file still has unresolved hard links"));
    }
    Ok(bytes)
}

// Read-only traversal: status and stop must never create an installation.
pub(crate) fn check_directories(
    home: &Path,
    path: &Path,
    uid: u32,
    private: bool,
) -> io::Result<()> {
    directory(home, uid, false)?;
    let mut current = home.to_path_buf();
    for part in path
        .strip_prefix(home)
        .map_err(|_| invalid("service escaped home"))?
        .components()
    {
        let Component::Normal(name) = part else {
            return Err(invalid("invalid service path"));
        };
        current.push(name);
        directory(&current, uid, false)?;
    }
    directory(path, uid, private)
}
