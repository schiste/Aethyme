use super::*;

pub(super) fn host_or_error(json: bool) -> Result<PathBuf, u8> {
    super::super::host_directory().ok_or_else(|| {
        report_error(
            json,
            "host_state_unavailable",
            "the host state directory cannot be resolved (set HOME or AETHYME_HOST_STATE_DIR)",
            exit_status::ENVIRONMENT,
        )
    })
}

pub(super) fn host_file(host: &Path) -> PathBuf {
    host.join("services.toml")
}

/// The host file's managed entries, with its refusals.
pub(super) fn load_host(host: &Path) -> Loaded {
    config::load(
        &config::Sources {
            host_file: Some(host_file(host)),
            repository: None,
            trusted_digests: Vec::new(),
        },
        &super::super::checkouts::GitCheckouts,
        None,
    )
}
