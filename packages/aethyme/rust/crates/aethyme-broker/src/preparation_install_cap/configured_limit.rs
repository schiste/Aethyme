//! The default and configured limit.

use super::*;

/// The default limit: half the CPUs, and one install per 4 GiB of physical
/// memory, whichever is smaller, at least 1 and at most [`INSTALL_CAP_MAX`].
pub(crate) fn default_install_limit(cpus: usize, memory_bytes: Option<u64>) -> u32 {
    let by_cpu = u64::try_from(cpus / 2).unwrap_or(u64::MAX).max(1);
    let by_memory = memory_bytes
        .map(|bytes| (bytes / DEFAULT_BYTES_PER_INSTALL).max(1))
        .unwrap_or(by_cpu);
    u32::try_from(by_cpu.min(by_memory))
        .unwrap_or(INSTALL_CAP_MAX)
        .clamp(1, INSTALL_CAP_MAX)
}

/// The configured limit, if any. An unreadable or invalid file counts as
/// unset and says why.
pub(crate) fn configured_limit(host_state: Option<&Path>) -> (Option<u32>, Option<String>) {
    let Some(host_state) = host_state else {
        return (None, None);
    };
    match std::fs::read_to_string(host_state.join(INSTALL_CAP_FILE)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (None, None),
        Err(error) => (None, Some(format!("{INSTALL_CAP_FILE}: {error}"))),
        Ok(text) => match parse_install_limit(&text) {
            Ok(limit) => (limit, None),
            Err(reason) => (None, Some(format!("{INSTALL_CAP_FILE}: {reason}"))),
        },
    }
}

/// Parse `[installs] max_concurrent`; `Ok(None)` when it is not set.
pub(crate) fn parse_install_limit(text: &str) -> Result<Option<u32>, String> {
    let file = toml::from_str::<InstallCapFile>(text).map_err(|error| error.to_string())?;
    match file.installs.max_concurrent {
        None => Ok(None),
        Some(limit) if (1..=INSTALL_CAP_MAX).contains(&limit) => Ok(Some(limit)),
        Some(limit) => Err(format!(
            "installs.max_concurrent must be 1..={INSTALL_CAP_MAX}, not {limit}"
        )),
    }
}
