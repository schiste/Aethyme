//! The process-wide memory, as the repository handle asks it.

use super::*;

pub(in super::super) fn root_for(path: &Path) -> Option<PathBuf> {
    with_memory(|memory| memory.root_for(path)).flatten()
}

pub(in super::super) fn remember_root(path: &Path, root: &Path) {
    with_memory(|memory| memory.remember_root(path, root));
}

pub(in super::super) fn common_dir_for(root: &Path) -> Option<PathBuf> {
    with_memory(|memory| memory.common_dir_for(root)).flatten()
}

pub(in super::super) fn remember_common_dir(root: &Path, common: &Path) {
    with_memory(|memory| memory.remember_common_dir(root, common));
}
