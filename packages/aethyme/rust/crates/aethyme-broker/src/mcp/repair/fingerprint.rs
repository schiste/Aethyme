use super::*;

/// A file's state at read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super) struct Fingerprint {
    pub(super) size: u64,
    pub(super) mtime_s: i64,
    pub(super) mtime_nsec: i64,
    pub(super) sha256: [u8; 32],
}

pub(in super::super) fn fingerprint(path: &Path) -> std::io::Result<(Vec<u8>, Fingerprint, u32)> {
    let bytes = std::fs::read(path)?;
    let metadata = std::fs::metadata(path)?;
    Ok((
        bytes.clone(),
        Fingerprint {
            size: metadata.len(),
            mtime_s: metadata.mtime(),
            mtime_nsec: metadata.mtime_nsec(),
            sha256: digest32(&bytes),
        },
        metadata.permissions().mode() & 0o7777,
    ))
}

pub(super) fn digest32(bytes: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(&Sha256::digest(bytes));
    out
}

/// The file to read and replace: the path itself, or a symlink's target
/// when that is inside `HOME`.
pub(in super::super) fn real_path(
    path: &Path,
    home: Option<&Path>,
) -> Result<PathBuf, &'static str> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| "absent")?;
    if !metadata.file_type().is_symlink() {
        return Ok(path.to_path_buf());
    }
    let target = path.canonicalize().map_err(|_| "refused_symlink")?;
    let home = home
        .and_then(|home| home.canonicalize().ok())
        .ok_or("refused_symlink")?;
    if !target.starts_with(&home) || !target.is_file() {
        return Err("refused_symlink");
    }
    // A target inside a Git checkout (dotfiles repositories) would turn a
    // repair into an uncommitted change there.
    if target
        .ancestors()
        .skip(1)
        .any(|directory| directory.join(".git").exists())
    {
        return Err("refused_symlink_into_repository");
    }
    Ok(target)
}
