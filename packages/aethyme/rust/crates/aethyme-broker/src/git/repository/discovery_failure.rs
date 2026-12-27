//! Proving that discovery could not succeed.

use super::*;

impl GitRepo {
    /// Why `git rev-parse` run in `path` is certain to find no checkout,
    /// decided from the filesystem alone; `None` leaves the question to Git.
    ///
    /// Git's discovery looks at `<dir>/.git` (a directory, or a file naming
    /// one) and then at `<dir>` itself as a bare repository, which needs a
    /// `<dir>/HEAD`, for `path` and then each parent in turn, and stops at
    /// the first `.git` it can use. Two shapes cannot succeed:
    ///
    /// - [`CheckoutDiscoveryFailure::NoGitEntry`]: neither `.git` nor `HEAD`
    ///   exists in `path` or in any ancestor, so every level is passed over.
    ///   A directory inside a checkout always has its checkout's `.git` in an
    ///   ancestor and is never answered here.
    /// - [`CheckoutDiscoveryFailure::DanglingPointer`]: `path/.git` is a
    ///   regular file of the exact `gitdir: <path>` form whose named directory
    ///   does not exist. Git refuses an unusable `.git` file outright rather
    ///   than walking on to the parent.
    ///
    /// Everything else goes to Git: any entry that exists or cannot be read,
    /// a pointer in any other form, symlinked entries, an environment that
    /// names a Git directory, an expired Git deadline (Git reports that as a
    /// timeout, which callers must keep seeing) and non-Unix platforms.
    pub(crate) fn checkout_discovery_certainly_fails(
        path: &Path,
    ) -> Option<CheckoutDiscoveryFailure> {
        fn absent(path: &Path) -> bool {
            matches!(
                std::fs::symlink_metadata(path),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound
            )
        }
        if !cfg!(unix)
            || !repository_identity_cache::environment_allows_memory()
            || active_git_deadline().is_some_and(|deadline| deadline <= Instant::now())
        {
            return None;
        }
        // Git runs with the physical directory as its working directory, so
        // the ancestors it walks are the canonical path's.
        let path = path.canonicalize().ok()?;
        if !std::fs::metadata(&path).ok()?.is_dir() {
            return None;
        }
        match std::fs::symlink_metadata(path.join(".git")) {
            Ok(metadata) => {
                return (metadata.is_file() && Self::git_file_names_missing_directory(&path))
                    .then_some(CheckoutDiscoveryFailure::DanglingPointer);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
        if !absent(&path.join("HEAD")) {
            return None;
        }
        for ancestor in path.ancestors().skip(1) {
            if !absent(&ancestor.join(".git")) || !absent(&ancestor.join("HEAD")) {
                return None;
            }
        }
        Some(CheckoutDiscoveryFailure::NoGitEntry)
    }

    /// Whether `<path>/.git` reads exactly as Git parses a `.git` file --
    /// `gitdir: ` then one path, with only line endings after it -- and the
    /// directory it names (relative to `path` when relative) does not exist.
    /// Anything Git might read differently answers `false`.
    fn git_file_names_missing_directory(path: &Path) -> bool {
        const POINTER_LIMIT: u64 = 4096;
        let Ok(file) = std::fs::File::open(path.join(".git")) else {
            return false;
        };
        let mut bytes = Vec::new();
        if file
            .take(POINTER_LIMIT + 1)
            .read_to_end(&mut bytes)
            .is_err()
            || bytes.len() as u64 > POINTER_LIMIT
        {
            return false;
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            return false;
        };
        let Some(target) = text.trim_end_matches(['\n', '\r']).strip_prefix("gitdir: ") else {
            return false;
        };
        if target.is_empty() || target.trim() != target || target.contains(['\n', '\r', '\0']) {
            return false;
        }
        let target = Path::new(target);
        let target = if target.is_absolute() {
            target.to_path_buf()
        } else {
            path.join(target)
        };
        matches!(
            std::fs::symlink_metadata(&target),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        )
    }
}
