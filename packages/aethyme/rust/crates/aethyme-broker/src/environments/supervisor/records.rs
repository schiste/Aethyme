//! Writing the supervisor's state files.

use super::{ExitRecord, SUPERVISOR_EXIT, SUPERVISOR_STATE, SupervisorRecord, now_ms};
use std::path::Path;
use std::{fs, io};

pub(super) fn record_exit(root: &Path, record: &SupervisorRecord, reason: &str) -> io::Result<()> {
    let exit = ExitRecord {
        pid: record.identity.pid,
        version: record.version.clone(),
        started_at_ms: record.started_at_ms,
        exited_at_ms: Some(now_ms()),
        reason: reason.to_string(),
    };
    let path = root.join(SUPERVISOR_EXIT);
    let mut temporary = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer(&mut temporary, &exit)?;
    temporary.persist(&path).map_err(|error| error.error)?;
    crate::host_state::protect_host_state_path(&path, false)?;
    Ok(())
}

pub(super) fn publish(root: &Path, record: &SupervisorRecord) -> io::Result<()> {
    let path = root.join(SUPERVISOR_STATE);
    let mut temporary = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer(&mut temporary, record)?;
    temporary.persist(&path).map_err(|error| error.error)?;
    crate::host_state::protect_host_state_path(&path, false)?;
    Ok(())
}

/// Remove the record only if it is still ours.
pub(super) fn withdraw(root: &Path, pid: i32) {
    let path = root.join(SUPERVISOR_STATE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(error) => {
            crate::warn_unrecorded("read supervisor state before removal", Err::<(), _>(error));
            return;
        }
    };
    let record = match serde_json::from_str::<SupervisorRecord>(&text) {
        Ok(record) => record,
        Err(error) => {
            crate::warn_unrecorded("parse supervisor state before removal", Err::<(), _>(error));
            return;
        }
    };
    if record.identity.pid != pid {
        return;
    }
    let result = match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    };
    crate::warn_unrecorded("remove supervisor state file", result);
}
