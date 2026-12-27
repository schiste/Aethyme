//! The marker a finished run leaves.

use super::*;

impl FinishedMarker {
    /// Whether this run alone is past the request threshold.
    pub(crate) fn large(&self) -> bool {
        !self.complete || self.bytes >= RETIREMENT_REQUEST_BYTES
    }
}

/// Write `marker` as `<scratch>/tmp-done/<name>`, a new regular file in a
/// private directory, never over an existing entry.
pub(super) fn write_marker(
    scratch: &Path,
    name: &str,
    marker: &FinishedMarker,
) -> Result<(), String> {
    let done = scratch.join(DONE_CONTAINER);
    private_directory(&done).map_err(|cause| format!("the done container: {cause}"))?;
    let text = serde_json::to_vec(marker).map_err(|error| error.to_string())?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(done.join(name))
        .map_err(|error| error.to_string())?;
    std::io::Write::write_all(&mut file, &text).map_err(|error| error.to_string())
}
