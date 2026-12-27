//! Inspecting the workspace metadata of a checkout.

use super::*;

pub(super) fn workspace_metadata(
    repository_root: &Path,
    worktree: &Path,
    check: MetadataCheck,
) -> bool {
    fn known_entries(dir: &Path, names: &[&str], check: MetadataCheck) -> Option<()> {
        if !fs::symlink_metadata(dir).ok()?.is_dir() {
            return None;
        }
        let mut count = 0;
        for entry in fs::read_dir(dir).ok()? {
            let name = entry.ok()?.file_name();
            if !names.iter().any(|expected| name == *expected) {
                return None;
            }
            count += 1;
        }
        (check == MetadataCheck::Residue || count == names.len()).then_some(())
    }

    /// `true` when a residue check finds `path` already removed.
    fn gone(path: &Path, check: MetadataCheck) -> bool {
        check == MetadataCheck::Residue
            && fs::symlink_metadata(path)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    }

    fn bounded_text(path: &Path) -> Option<String> {
        use std::io::Read;

        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;

            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        if !fs::symlink_metadata(path).ok()?.is_file() {
            return None;
        }
        let file = options.open(path).ok()?;
        if !file.metadata().ok()?.is_file() {
            return None;
        }
        let mut content = String::new();
        file.take(4097).read_to_string(&mut content).ok()?;
        (content.len() <= 4096).then_some(content)
    }

    fn validate(repository_root: &Path, worktree: &Path, check: MetadataCheck) -> Option<()> {
        let metadata = worktree.join(".jj");
        let working_copy = metadata.join("working_copy");
        known_entries(&metadata, &[".gitignore", "repo", "working_copy"], check)?;
        if !gone(&working_copy, check) {
            known_entries(&working_copy, &["checkout", "tree_state", "type"], check)?;
        }
        for (path, expected) in [
            (metadata.join(".gitignore"), "/*\n"),
            (working_copy.join("type"), "local"),
        ] {
            if !gone(&path, check) && bounded_text(&path)? != expected {
                return None;
            }
        }
        for path in [
            working_copy.join("checkout"),
            working_copy.join("tree_state"),
        ] {
            if !gone(&path, check) && !fs::symlink_metadata(&path).ok()?.is_file() {
                return None;
            }
        }
        if gone(&metadata.join("repo"), check) {
            return Some(());
        }
        let pointer = bounded_text(&metadata.join("repo"))?;
        let source = metadata.join(pointer.trim_end()).canonicalize().ok()?;
        let expected = repository_root.join(".jj/repo");
        if !fs::symlink_metadata(&expected).ok()?.is_dir() {
            return None;
        }
        (source == expected.canonicalize().ok()?).then_some(())
    }

    validate(repository_root, worktree, check).is_some()
}
