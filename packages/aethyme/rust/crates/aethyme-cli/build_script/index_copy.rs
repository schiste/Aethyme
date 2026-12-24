//! A private copy of the Git index for the dirty check.

use super::*;

impl Drop for TemporaryGitIndex {
    fn drop(&mut self) {
        let mut lock_path = self.path.as_os_str().to_os_string();
        lock_path.push(".lock");
        let _remove_lock_result = fs::remove_file(PathBuf::from(lock_path));
        let _remove_index_result = fs::remove_file(&self.path);
    }
}

pub(super) fn copied_git_index_for_diff(manifest_dir: &Path) -> Option<TemporaryGitIndex> {
    // A split index links to sharedindex.* in the real Git directory. Do not
    // ask Git to resolve that link: reading it can refresh watched metadata.
    // Rebuild conservatively until a non-split index is available.
    let git_dir = canonical_git_directory(manifest_dir, &["rev-parse", "--absolute-git-dir"])?;
    let mut git_admin_entries = 0usize;
    for entry in fs::read_dir(&git_dir).ok()? {
        let entry = entry.ok()?;
        git_admin_entries = git_admin_entries.checked_add(1)?;
        if git_admin_entries > MAX_GIT_ADMIN_ENTRIES {
            return None;
        }
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with("sharedindex.")
        {
            return None;
        }
    }

    let source_index_path = git_dir.join("index");
    if !fs::symlink_metadata(&source_index_path)
        .ok()?
        .file_type()
        .is_file()
    {
        return None;
    }
    let source = fs::File::open(source_index_path).ok()?;
    let source_metadata = source.metadata().ok()?;
    if !source_metadata.is_file() || source_metadata.len() > MAX_GIT_INDEX_BYTES {
        return None;
    }

    let out_dir = fs::canonicalize(PathBuf::from(std::env::var_os("OUT_DIR")?)).ok()?;
    let path = out_dir.join(format!(
        ".aethyme-source-identity-index-{}",
        std::process::id()
    ));
    let mut copied_index = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .ok()?;
    let temporary_index = TemporaryGitIndex { path };
    let mut limited_source = source.take(MAX_GIT_INDEX_BYTES + 1);
    let copy_result = std::io::copy(&mut limited_source, &mut copied_index);
    drop(copied_index);
    let copied_bytes = copy_result.ok()?;
    if copied_bytes != source_metadata.len() || copied_bytes > MAX_GIT_INDEX_BYTES {
        return None;
    }
    Some(temporary_index)
}
