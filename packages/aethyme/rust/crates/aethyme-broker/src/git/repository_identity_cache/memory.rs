//! Remembering and recalling one answer.

use super::*;

impl Memory {
    pub(in super::super) fn root_for(&self, path: &Path) -> Option<PathBuf> {
        let (root, entry) = self.roots.get(path)?;
        // A repository created inside the path since would change the answer.
        let same_checkout = root == path || !path.join(".git").exists();
        (same_checkout && git_entry(root).as_ref() == Some(entry)).then(|| root.clone())
    }

    pub(in super::super) fn remember_root(&mut self, path: &Path, root: &Path) {
        if let Some(entry) = git_entry(root) {
            self.roots
                .insert(path.to_path_buf(), (root.to_path_buf(), entry));
        }
    }

    pub(in super::super) fn common_dir_for(&self, root: &Path) -> Option<PathBuf> {
        let (common, entry) = self.common_dirs.get(root)?;
        (git_entry(root).as_ref() == Some(entry) && common.is_dir()).then(|| common.clone())
    }

    pub(in super::super) fn remember_common_dir(&mut self, root: &Path, common: &Path) {
        if let Some(entry) = git_entry(root) {
            self.common_dirs
                .insert(root.to_path_buf(), (common.to_path_buf(), entry));
        }
    }
}
