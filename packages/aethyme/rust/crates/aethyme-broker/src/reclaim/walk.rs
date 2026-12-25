//! Collecting the directories of a root.

use super::*;

/// What stays fixed while one worktree is walked.
pub(super) struct Walk<'a> {
    pub(super) worktree: &'a Path,
    pub(super) checkout: Option<&'a crate::git::GitRepo>,
    pub(super) active: &'a [PathBuf],
    pub(super) extras: &'a [String],
    pub(super) sizing: Sizing,
}

impl Walk<'_> {
    pub(super) fn collect(&self, dir: &Path, found: &mut Vec<ReclaimCandidate>, depth: usize) {
        // Build trees are shallow relative to a repository; this bounds the
        // walk on a directory whose whole problem is that it is enormous.
        if depth > 6 {
            return;
        }
        let Ok(entries) = read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if !kind.is_dir() || kind.is_symlink() {
                continue;
            }
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name == ".git" {
                continue;
            }
            if is_artefact_directory_with_extras(name, self.extras) {
                let mut candidate = classify(&path, self.worktree, 0, self.active);
                candidate.bytes = match self.sizing {
                    Sizing::Measure => Some(directory_bytes(&path)),
                    Sizing::Skip => None,
                };
                if candidate.reclaimable
                    && let Some(reason) = git_protection(self.checkout, self.worktree, &path)
                {
                    candidate.reclaimable = false;
                    candidate.reason = reason;
                }
                found.push(candidate);
                continue;
            }
            self.collect(&path, found, depth + 1);
        }
    }
}

/// `read_dir`, recording each directory a test scan opens.
pub(super) fn read_dir(path: &Path) -> io::Result<std::fs::ReadDir> {
    #[cfg(test)]
    WALKED.with(|walked| walked.borrow_mut().push(path.to_path_buf()));
    std::fs::read_dir(path)
}
