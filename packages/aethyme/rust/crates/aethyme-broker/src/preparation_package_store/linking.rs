//! Directories and links of the store.

use super::*;

/// Create `path` as a real directory (one level), refusing a symlink or any
/// other file type in its place.
pub(crate) fn ensure_real_directory(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => Err(
            io::Error::other(format!("{} is not a real directory", path.display())),
        ),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => match fs::create_dir(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                match fs::symlink_metadata(path) {
                    Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                        Ok(())
                    }
                    _ => Err(io::Error::other(format!(
                        "{} is not a real directory",
                        path.display()
                    ))),
                }
            }
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    }
}

/// Create the shared store for `cache_dir` and one real directory per
/// manager `names`, returning the store root.
pub(crate) fn ensure_shared_store(cache_dir: &Path, names: &[&str]) -> io::Result<PathBuf> {
    let store_root = shared_store_root(cache_dir)
        .ok_or_else(|| io::Error::other("the preparation-cache directory has no parent"))?;
    if let Some(packages) = store_root.parent() {
        ensure_real_directory(packages)?;
    }
    ensure_real_directory(&store_root)?;
    for name in names {
        ensure_real_directory(&store_root.join(name))?;
    }
    Ok(store_root)
}

/// Point each manager directory of the digest directory `cache_dir` at the
/// repository-wide store with a relative symlink, so a command written against
/// `$AETHYME_PREPARE_CACHE_DIR/<name>` (the form `prepare draft` writes)
/// shares the store too. An existing entry is left as it is: a real directory
/// from the earlier layout keeps serving the digest it was made for, and a
/// concurrent preparation of the same digest may have linked it already.
/// Returns the names linked by this call.
pub(crate) fn link_digest_directory(cache_dir: &Path, names: &[&str]) -> io::Result<Vec<String>> {
    ensure_shared_store(cache_dir, names)?;
    let mut linked = Vec::new();
    for name in names {
        let link = cache_dir.join(name);
        match fs::symlink_metadata(&link) {
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let target = Path::new("..")
            .join(SHARED_PACKAGE_STORE_DIR)
            .join(platform_component())
            .join(name);
        match symlink_directory(&target, &link) {
            Ok(()) => linked.push((*name).to_owned()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Ok(linked)
}
