//! Storage and runtime context of a gate run.

use super::*;

pub(crate) struct GateExecutionContext<'a> {
    pub cache_policy: CachePolicy,
    pub comparison_base: Option<&'a str>,
    pub progress: &'a dyn GateProgressSink,
}

/// Storage locations captured by the owning Broker handle. Standalone gate
/// APIs leave these unset and retain their existing environment-based
/// defaults; Broker-backed runs pass the exact paths captured at open time.
#[derive(Debug, Clone, Default)]
pub(crate) enum GateStorageLocations {
    /// Standalone gate APIs retain their process-environment defaults.
    #[default]
    Defaults,
    /// Broker-backed runs use the paths captured when that Broker opened.
    /// A captured `None` remains unavailable; it must not silently resolve a
    /// later, possibly different process-environment value.
    Captured {
        host_resource_db_path: Option<PathBuf>,
        host_cache_dir: Option<PathBuf>,
    },
}

impl GateStorageLocations {
    pub(crate) fn resource_db_path(&self) -> Result<PathBuf, String> {
        match self {
            Self::Defaults => {
                crate::default_host_resource_db_path().map_err(|error| error.to_string())
            }
            Self::Captured {
                host_resource_db_path: Some(path),
                ..
            } => Ok(path.clone()),
            Self::Captured {
                host_resource_db_path: None,
                ..
            } => Err("the broker's captured host resource database path is unavailable".into()),
        }
    }

    pub(crate) fn cache_dir(&self) -> Option<PathBuf> {
        match self {
            Self::Defaults => crate::host_state::default_host_cache_dir(),
            Self::Captured { host_cache_dir, .. } => host_cache_dir.clone(),
        }
    }

    /// The directory managed gate caches go under (`<dir>/gates/<repository
    /// key>/<cache key>`): the host cache, or the adopted storage root
    /// `<host state>/storage.toml` `[placement] gate_caches = "storage"`
    /// names, while it qualifies. A missing or unqualified root falls back to
    /// the host cache (counted by reason). A cache left in the other location
    /// is never reused: it is only a cache, and the storage worker evicts the
    /// host one once it is unleased.
    pub(crate) fn gate_cache_dir(&self) -> Option<PathBuf> {
        let host_cache = self.cache_dir()?;
        let host_state = match self {
            Self::Defaults => crate::host_state::default_host_state_dir(),
            Self::Captured {
                host_resource_db_path,
                ..
            } => host_resource_db_path
                .as_deref()
                .and_then(Path::parent)
                .map(Path::to_path_buf),
        };
        if let Some(host_state) = host_state {
            use crate::storage_ledger::placement;
            if let Some(root) =
                placement::resolve(&host_state, placement::Data::GateCaches).storage_root
            {
                return Some(root);
            }
        }
        Some(host_cache)
    }
}

/// Per-run host sampling and progress dependencies. Tests inject deterministic
/// load readings; production uses the system load sampler.
pub(super) struct GateRuntimeContext<'a> {
    pub(super) progress: &'a dyn GateProgressSink,
    pub(super) admission_host: &'a dyn crate::gate_admission::AdmissionHost,
    pub(super) deadline: Option<Instant>,
    pub(super) comparison_base: Option<&'a str>,
    pub(super) storage: GateStorageLocations,
    /// The checkout is a submit verification slot the broker just
    /// materialized and nothing has written to yet, so its tree may be hashed
    /// with [`GitRepo::working_tree_hash_observation_for_fresh_checkout`].
    pub(super) fresh_checkout: bool,
    /// The verification slot holding `checkout`, when a gate may hand it back
    /// while it waits for admission (submit verification only).
    pub(super) slot_handoff: Option<&'a dyn VerificationSlotHandoff>,
}
