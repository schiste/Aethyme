//! Where views live and what they are called.

use super::*;

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn short(id: &SourceSnapshotId) -> &str {
    let digest = id.as_str().trim_start_matches("sha256:");
    &digest[..16]
}

pub(crate) fn views_root(store: &CollaborationStore) -> PathBuf {
    store.project_dir().join(VIEWS_DIR)
}

/// The name of `snapshot`'s view under `profile`.
pub fn view_name(snapshot: &SourceSnapshotId, profile: &ViewProfile) -> String {
    format!("view-{}-{}", short(snapshot), &profile.digest()[..16])
}
