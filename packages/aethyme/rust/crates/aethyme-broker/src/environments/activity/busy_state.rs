//! Whether live busy markers keep an environment awake.

use super::{
    BUSY_DIRECTORY, BusyState, MAX_BUSY_MARKER_BYTES, busy_cap_reached, env_dir,
    marker_started_at_ms, now_ms, open_busy_marker, same_file_identity, same_path_entry,
};
use crate::environments::identity::ProcessIdentity;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::time::Duration;

/// Whether any busy marker names a command that is still running.
///
/// A marker is live exactly while its recorded pid runs with the recorded
/// start time. Only the command process matters here, not its process group:
/// `env exec` leaves the command in the caller's group so ^C reaches it. A
/// marker is removed only when process absence is proven. Unreadable or
/// otherwise uncertain markers remain busy indefinitely.
pub fn has_live_busy_marker(root: &Path, env_id: &str) -> bool {
    busy_state(root, env_id, now_ms(), None) != BusyState::Idle
}

/// [`has_live_busy_marker`], with a proven-live marker at least `cap` old
/// reported as [`BusyState::Capped`] (kept: its command still runs).
pub fn busy_state(root: &Path, env_id: &str, now: i64, cap: Option<Duration>) -> BusyState {
    let Some(directory) = env_dir(root, env_id).map(|d| d.join(BUSY_DIRECTORY)) else {
        return BusyState::Busy;
    };
    let directory_metadata = match fs::symlink_metadata(&directory) {
        Ok(metadata) if metadata.file_type().is_dir() => metadata,
        Err(error) => return busy_state_for_directory_error(&error),
        _ => return BusyState::Busy,
    };
    let entries = match fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) => return busy_state_for_directory_error(&error),
    };
    let mut busy = false;
    let mut capped = false;
    for entry in entries {
        if !same_path_entry(&directory, &directory_metadata) {
            busy = true;
            break;
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => {
                busy = true;
                continue;
            }
        };
        let path = entry.path();
        let path_metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_file() => metadata,
            _ => {
                busy = true;
                continue;
            }
        };
        let file = match open_busy_marker(&path) {
            Ok(file) => file,
            Err(_) => {
                busy = true;
                continue;
            }
        };
        let opened_metadata = match file.metadata() {
            Ok(metadata)
                if metadata.file_type().is_file()
                    && same_file_identity(&path_metadata, &metadata)
                    && same_path_entry(&path, &metadata) =>
            {
                metadata
            }
            _ => {
                busy = true;
                continue;
            }
        };
        let mut bytes = Vec::new();
        if (&file)
            .take(MAX_BUSY_MARKER_BYTES + 1)
            .read_to_end(&mut bytes)
            .is_err()
            || bytes.len() as u64 > MAX_BUSY_MARKER_BYTES
        {
            busy = true;
            continue;
        }
        let metadata = match file.metadata() {
            Ok(metadata)
                if same_file_identity(&opened_metadata, &metadata)
                    && same_path_entry(&path, &metadata) =>
            {
                metadata
            }
            _ => {
                busy = true;
                continue;
            }
        };
        let identity = match serde_json::from_slice::<ProcessIdentity>(&bytes) {
            Ok(identity) => identity,
            Err(_) => {
                busy = true;
                continue;
            }
        };
        let expected_name = format!("{}-{}", identity.pid, identity.start_time);
        if entry.file_name().to_str() != Some(expected_name.as_str()) {
            busy = true;
            continue;
        }
        match identity.observe_process() {
            super::super::identity::Observation::Gone => {
                if !same_path_entry(&directory, &directory_metadata)
                    || !same_path_entry(&path, &metadata)
                {
                    busy = true;
                    continue;
                }
                match fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    Err(_) => busy = true,
                }
            }
            super::super::identity::Observation::Unproven => busy = true,
            super::super::identity::Observation::Alive => match cap {
                None => busy = true,
                Some(cap) => match marker_started_at_ms(&metadata)
                    .and_then(|started| busy_cap_reached(now, started, cap))
                {
                    Some(true) => capped = true,
                    Some(false) | None => busy = true,
                },
            },
        }
    }
    if !same_path_entry(&directory, &directory_metadata) {
        busy = true;
    }
    if busy {
        BusyState::Busy
    } else if capped {
        BusyState::Capped
    } else {
        BusyState::Idle
    }
}

pub(super) fn busy_state_for_directory_error(error: &std::io::Error) -> BusyState {
    if error.kind() == ErrorKind::NotFound {
        BusyState::Idle
    } else {
        BusyState::Busy
    }
}
