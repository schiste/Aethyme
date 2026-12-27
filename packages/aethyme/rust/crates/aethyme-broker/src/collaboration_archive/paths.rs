//! Where objects and spools live.

use super::*;

/// Explicit limits for a single retained snapshot reconstruction. These are
/// supplied by the production caller so legacy archive reads keep their existing
/// contract. Byte totals count every manifest entry, including repeated CAS IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReconstructionLimits {
    pub(crate) max_manifest_bytes: usize,
    pub(crate) max_file_bytes: usize,
    pub(crate) max_output_bytes: usize,
    pub(crate) max_entries: usize,
    pub(crate) max_nodes: usize,
    pub(crate) max_path_depth: usize,
    pub(crate) max_component_bytes: usize,
}

impl ReconstructionLimits {
    pub(crate) const fn with_max_output_bytes(mut self, max_output_bytes: usize) -> Self {
        self.max_output_bytes = max_output_bytes;
        self
    }
}

pub(crate) fn objects_dir(store: &CollaborationStore) -> PathBuf {
    store.project_dir().join("objects/sha256")
}

pub(crate) fn spool_dir(store: &CollaborationStore) -> PathBuf {
    store.project_dir().join("spool/archive")
}
