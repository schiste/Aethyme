//! Resolving a parent without arbitrary symlinks.

use super::*;

pub(super) fn canonical_parent_without_arbitrary_symlinks(
    path: &Path,
) -> io::Result<std::path::PathBuf> {
    let canonical = std::fs::canonicalize(path)?;
    if canonical == path {
        return Ok(canonical);
    }

    #[cfg(target_os = "macos")]
    for (alias, target) in [
        (Path::new("/var"), Path::new("/private/var")),
        (Path::new("/tmp"), Path::new("/private/tmp")),
    ] {
        if let Ok(suffix) = path.strip_prefix(alias) {
            let expected = target.join(suffix);
            if canonical == expected {
                return Ok(canonical);
            }
        }
    }

    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "refusing tree removal through an unsupported symlinked ancestor",
    ))
}
