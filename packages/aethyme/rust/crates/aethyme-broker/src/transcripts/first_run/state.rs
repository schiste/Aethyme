//! The first-run record on disk: reading, noticing, acknowledging.

use super::*;

/// The recorded state; empty when the file is absent or unreadable (which
/// keeps the worker waiting, the safe side).
pub(crate) fn read(host_dir: &Path) -> FirstRunState {
    fs::read_to_string(host_dir.join(STATE_FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write(host_dir: &Path, state: &FirstRunState) -> Result<(), String> {
    let path = host_dir.join(STATE_FILE);
    let text = serde_json::to_string(state)
        .map_err(|error| format!("cannot render the first-run state: {error}"))?;
    super::super::ensure_private_directory(host_dir)
        .map_err(|error| format!("cannot create the transcript state directory: {error}"))?;
    crate::atomic_file::with_synced_temporary(&path, text.as_bytes(), |temporary| {
        fs::rename(temporary, &path)?;
        crate::host_state::protect_host_state_path(&path, false)
    })
    .map_err(|error| format!("cannot write the first-run state: {error}"))?;
    super::super::sync_directory(host_dir);
    Ok(())
}

/// Record that the notice was shown at `now_ms`, unless it already was.
pub(crate) fn record_notice(host_dir: &Path, now_ms: i64) -> Result<FirstRunState, String> {
    let mut state = read(host_dir);
    if state.noticed_at_ms.is_none() {
        state.noticed_at_ms = Some(now_ms);
        write(host_dir, &state)?;
    }
    Ok(state)
}

/// Record that the owner archived by hand (`by` names how), unless already
/// recorded.
pub(crate) fn acknowledge(host_dir: &Path, now_ms: i64, by: &str) -> Result<(), String> {
    let mut state = read(host_dir);
    if state.acknowledged_at_ms.is_none() {
        state.acknowledged_at_ms = Some(now_ms);
        state.acknowledged_by = Some(by.to_string());
        write(host_dir, &state)?;
    }
    Ok(())
}
