//! The profiles and unit names of a target.

use super::*;

/// Profile directories directly under the target (`debug`, `release`, a
/// custom profile): those holding a `.fingerprint` directory.
pub(super) fn profiles(target: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(target) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_real_directory(path) && is_real_directory(&path.join(".fingerprint")))
        .collect();
    found.sort();
    found
}

pub(super) fn is_real_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// `(package, hash)` for a cargo unit directory name `<package>-<16 hex>`.
pub(super) fn unit_name(name: &str) -> Option<(&str, &str)> {
    let (package, hash) = name.rsplit_once('-')?;
    (!package.is_empty() && hash.len() == 16 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then_some((package, hash))
}
