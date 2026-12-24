//! The directories the store walks.

use std::path::PathBuf;

use super::FragmentStore;
use crate::layout::{AETHYME_DIR, GRAPH_SUBDIR, INDEX_SUBDIR, OVERLAYS_SUBDIR};

impl FragmentStore {
    pub(super) fn graph_dir(&self) -> PathBuf {
        self.repo_root.join(AETHYME_DIR).join(GRAPH_SUBDIR)
    }

    pub(super) fn index_dir(&self) -> PathBuf {
        self.graph_dir().join(INDEX_SUBDIR)
    }

    pub(super) fn overlays_dir(&self) -> PathBuf {
        self.graph_dir().join(OVERLAYS_SUBDIR)
    }
}
