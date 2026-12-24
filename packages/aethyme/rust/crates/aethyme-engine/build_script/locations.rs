//! The paths whose change reruns this script.

use super::*;

pub(super) fn manifest_dir() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR")?);
    let absolute = if path.is_absolute() {
        path
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    fs::canonicalize(absolute).ok()
}

pub(super) fn canonical_git_directory(manifest_dir: &Path, args: &[&str]) -> Option<PathBuf> {
    let reported = PathBuf::from(git_output(manifest_dir, args)?);
    let absolute = if reported.is_absolute() {
        reported
    } else {
        manifest_dir.join(reported)
    };
    let canonical = fs::canonicalize(absolute).ok()?;
    let metadata = fs::symlink_metadata(&canonical).ok()?;
    metadata.file_type().is_dir().then_some(canonical)
}
