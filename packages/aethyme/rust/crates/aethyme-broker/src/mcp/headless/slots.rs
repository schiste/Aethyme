//! Per-user advisory locks. Never unlink slot files: contenders must lock
//! the same inode, including after a proxy dies without running destructors.
use std::collections::HashSet;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub(super) struct Slots {
    pub directory: PathBuf,
    pub limit: fn() -> u32,
    pub hold: Duration,
    pub lease: Option<File>,
    pub pending: HashSet<String>,
    pub deadline: Option<Instant>,
}

impl Slots {
    pub fn admit(&mut self, id: String) -> io::Result<bool> {
        if self.pending.contains(&id) {
            return Err(io::Error::other("duplicate outstanding tool id"));
        }
        if self.lease.is_none() {
            let _span = crate::phase_telemetry::span("mcp_headless_admit");
            std::fs::create_dir_all(&self.directory)?;
            // Probe enough free slots to respect a reduced limit even when
            // existing holders occupy the higher-numbered files.
            let needed = 4 - (self.limit)();
            let mut free = Vec::new();
            for index in 0..3 {
                let file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW)
                    .open(self.directory.join(format!("browser-{index}.lock")))?;
                match file.try_lock() {
                    Ok(()) => {
                        free.push(file);
                        if free.len() < needed as usize {
                            continue;
                        }
                        self.lease = free.pop();
                        break;
                    }
                    Err(TryLockError::WouldBlock) => continue,
                    Err(TryLockError::Error(error)) => return Err(error),
                }
            }
        }
        if self.lease.is_none() {
            return Ok(false);
        }
        self.deadline = None;
        self.pending.insert(id);
        Ok(true)
    }

    pub fn answered(&mut self, id: &str) {
        if self.pending.remove(id) && self.pending.is_empty() {
            self.deadline = Some(Instant::now() + self.hold);
        }
    }

    pub fn expire(&mut self) {
        if self.deadline.is_some_and(|when| Instant::now() >= when) {
            self.lease = None;
            self.deadline = None;
        }
    }
}

pub(super) fn host_limit() -> u32 {
    use crate::gc::unattended_pacing::{PressureSignal, SystemPressure};
    use crate::resources::{MemoryAdmission, pressure_adjusted_limit};
    pressure_adjusted_limit(
        3,
        MemoryAdmission::from_sample(SystemPressure::new().sample()),
    )
}
