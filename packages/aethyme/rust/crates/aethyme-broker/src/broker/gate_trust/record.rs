//! The trust record on disk: where it is and how it is read.

use super::*;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct TrustRecord {
    pub(super) schema_version: u32,
    pub(super) repository: String,
    pub(super) trusted: Vec<TrustedPolicy>,
    /// Approved environment components. Apart from `trusted`, so the gate
    /// bound and grandfathering are unaffected.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) environment_commands: Vec<environment::Unit>,
}

/// Where one repository's trust record lives.
pub(crate) fn record_path(main_root: &Path) -> Result<PathBuf, BrokerOpError> {
    let base = crate::host_state::default_host_state_dir().ok_or_else(|| {
        BrokerOpError::Store(BrokerError::Io {
            path: PathBuf::from(RECORD_DIR),
            source: std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no host state directory: set HOME or AETHYME_HOST_STATE_DIR",
            ),
        })
    })?;
    record_path_for_host_state(main_root, &base)
}

/// The trust-record path under the host-state root captured by a Broker.
pub(crate) fn record_path_for_host_state(
    main_root: &Path,
    host_state_dir: &Path,
) -> Result<PathBuf, BrokerOpError> {
    let common = GitRepo::discover(main_root)
        .ok()
        .and_then(|repo| repo.git_common_dir().ok());
    let key = crate::host_state::repository_key(main_root, common.as_deref());
    Ok(host_state_dir.join(RECORD_DIR).join(format!("{key}.json")))
}

pub(super) fn io_error(path: &Path, source: std::io::Error) -> BrokerOpError {
    BrokerOpError::Store(BrokerError::Io {
        path: path.to_path_buf(),
        source: std::io::Error::new(
            source.kind(),
            crate::host_state::describe_host_state_io(path, &source),
        ),
    })
}

pub(super) fn read_record(path: &Path) -> Result<Option<TrustRecord>, BrokerOpError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(io_error(path, source)),
    };
    // A record that cannot be read proves nothing was approved: fail closed
    // rather than treat it as absent, which would re-open grandfathering.
    serde_json::from_slice(&bytes).map(Some).map_err(|error| {
        io_error(
            path,
            std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string()),
        )
    })
}
