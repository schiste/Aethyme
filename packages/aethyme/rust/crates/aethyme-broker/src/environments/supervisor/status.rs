//! Reading the supervisor's state.

use super::{
    DEFAULT_LINGER, ExitRecord, SUPERVISOR_EXIT, SUPERVISOR_STATE, SupervisorRecord,
    SupervisorStatus, UNRECORDED_EXIT,
};
use crate::environments::identity::Observation;
use std::fs;
use std::path::Path;

impl SupervisorStatus {
    pub fn running(&self) -> bool {
        self.state == "running"
    }

    /// One line for `env status`.
    pub fn describe(&self) -> String {
        let mut line = match self.pid {
            Some(pid) => format!("supervisor: {} (pid {pid}", self.state),
            None => format!("supervisor: {} (", self.state),
        };
        match (&self.pid, &self.last_exit) {
            (Some(_), _) => {
                if let Some(version) = &self.version {
                    line.push_str(&format!(", v{version}"));
                }
                line.push(')');
            }
            (None, Some(exit)) => {
                let at = exit
                    .exited_at_ms
                    .map(|ms| format!(" at {}", crate::cli::insights::timestamp_millis(ms)))
                    .unwrap_or_default();
                line.push_str(&format!(
                    "last exit{at}: {}, v{}; idle parking and wake on request are not running)",
                    exit.reason, exit.version
                ));
            }
            (None, None) => line.push_str("idle parking and wake on request are not running)"),
        }
        if let (Some(installed), Some(version)) = (&self.installed_version, &self.version) {
            line.push_str(&format!(
                "\nwarning: the supervisor runs v{version} but this binary is v{installed}; it keeps the old code until it exits (after {}s idle) or is stopped",
                DEFAULT_LINGER.as_secs()
            ));
        }
        line.push('\n');
        line
    }
}

fn read_exit(root: &Path) -> Option<ExitRecord> {
    serde_json::from_str(&fs::read_to_string(root.join(SUPERVISOR_EXIT)).ok()?).ok()
}

pub fn status(root: &Path) -> SupervisorStatus {
    let absent = |last_exit: Option<ExitRecord>| SupervisorStatus {
        state: "absent",
        pid: None,
        started_at_ms: None,
        version: None,
        last_exit,
        installed_version: None,
    };
    let record = fs::read_to_string(root.join(SUPERVISOR_STATE))
        .ok()
        .and_then(|text| serde_json::from_str::<SupervisorRecord>(&text).ok());
    let Some(record) = record else {
        return absent(read_exit(root));
    };
    let state = match record.identity.observe() {
        Observation::Alive => "running",
        Observation::Gone => {
            // A record whose process is gone: its own exit record says why,
            // and without one the supervisor never got to write it.
            let exit = read_exit(root)
                .filter(|exit| {
                    exit.pid == record.identity.pid && exit.started_at_ms == record.started_at_ms
                })
                .unwrap_or_else(|| ExitRecord {
                    pid: record.identity.pid,
                    version: record.version.clone(),
                    started_at_ms: record.started_at_ms,
                    exited_at_ms: None,
                    reason: UNRECORDED_EXIT.into(),
                });
            return absent(Some(exit));
        }
        Observation::Unproven => "unproven",
    };
    let installed = env!("CARGO_PKG_VERSION");
    SupervisorStatus {
        state,
        pid: Some(record.identity.pid),
        started_at_ms: Some(record.started_at_ms),
        installed_version: (record.version != installed).then(|| installed.to_string()),
        version: Some(record.version),
        last_exit: None,
    }
}
