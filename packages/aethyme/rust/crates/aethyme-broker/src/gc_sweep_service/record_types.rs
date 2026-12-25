//! An installation record and why it is dead.

use super::*;

/// Archived installation records kept beside a service, newest first.
pub(super) const RECORD_ARCHIVES_KEPT: usize = 5;

/// Where replaced or removed installation records go, inside the service
/// directory (never under `LaunchAgents`, where launchd would load a unit).
pub(super) const RECORD_ARCHIVE_DIRECTORY: &str = "archive";

/// What is recorded for this repository's service, read without requiring
/// the unit file or a valid current plan: enough to tell whether the record
/// is dead. Every field comes from the repository's own namespace.
#[derive(Debug, Clone)]
pub(crate) struct InstallationRecord {
    pub(crate) directory: PathBuf,
    pub(crate) unit_path: PathBuf,
    pub(crate) label: String,
    pub(crate) uid: u32,
    pub(crate) plan_bytes: Option<Vec<u8>>,
    pub(crate) plan_digest: Option<String>,
    pub(crate) runtime_version: Option<String>,
    pub(crate) router: Option<PathBuf>,
    /// The recorded installation root, whose `current` selector says
    /// whether the recorded runtime is still the selected one.
    pub(crate) managed_root: Option<PathBuf>,
    pub(crate) unit_present: bool,
    /// SHA-256 of the unit file when it is a readable private owned file:
    /// what `uninstall` takes as confirmation when no plan is recorded.
    pub(crate) unit_digest: Option<String>,
}

impl InstallationRecord {
    /// Whether anything is recorded at all.
    pub(super) fn exists(&self) -> bool {
        self.plan_bytes.is_some() || self.unit_present
    }

    pub(super) fn runtime_present(&self) -> Option<bool> {
        self.router.as_ref().map(|router| router.exists())
    }

    /// Why this record can be replaced or removed without touching a live
    /// service: launchd must answer that the label is not loaded (an unknown
    /// answer proves nothing), and either the unit file is gone or the
    /// recorded runtime binary it would run is gone.
    pub(crate) fn dead_reason(
        &self,
        label: crate::scheduled_service::launchd::LabelState,
    ) -> Option<&'static str> {
        if label != crate::scheduled_service::launchd::LabelState::NotLoaded {
            return None;
        }
        if !self.unit_present {
            return Some("unit_file_missing_and_label_not_loaded");
        }
        if self.plan_bytes.is_none() {
            return Some("plan_missing_and_label_not_loaded");
        }
        if self.runtime_present() == Some(false) {
            return Some("recorded_runtime_missing_and_label_not_loaded");
        }
        None
    }
}
