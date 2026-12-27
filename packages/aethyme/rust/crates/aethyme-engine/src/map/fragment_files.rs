//! Building the graph.

use super::*;

mod snapshot;
pub(super) use snapshot::{collect_fragment_files, read_all_fragments, snapshot_from_files};

impl RepoView for FragmentFilesView {
    fn name(&self) -> &str {
        &self.name
    }

    fn root_path(&self) -> &str {
        &self.root_path
    }

    fn vcs(&self) -> &str {
        "git"
    }

    fn files(&self) -> &[RepoFileView] {
        &self.files
    }
}
