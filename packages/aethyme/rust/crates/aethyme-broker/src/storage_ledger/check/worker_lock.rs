//! Taking the single worker lock and keeping it alive.

use super::*;

/// The worker lock record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockRecord {
    pub pid: u32,
    pub started: String,
    pub heartbeat_ms: u64,
    pub token: String,
}

/// Whether a recorded process is still the one recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    Alive,
    Gone,
    Unknown,
}

pub fn owner_state(pid: u32, started: &str) -> Owner {
    let Ok(target) = libc::pid_t::try_from(pid) else {
        return Owner::Unknown;
    };
    if target <= 1 || started.is_empty() {
        return Owner::Unknown;
    }
    // SAFETY: kill with signal 0 sends nothing; it only checks existence.
    let probed = unsafe { libc::kill(target, 0) };
    if probed != 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
        return Owner::Gone;
    }
    match crate::mcp::hub::process_start(pid) {
        Some(current) if current == started => Owner::Alive,
        Some(_) => Owner::Gone,
        None => Owner::Unknown,
    }
}

/// A held worker lock.
pub struct WorkerLock {
    pub(super) path: PathBuf,
    pub(super) record: LockRecord,
    pub(super) lost: bool,
}

impl WorkerLock {
    /// Take the lock, taking over one whose owner is gone or whose heartbeat
    /// is stale. `Err` names who holds it.
    pub fn acquire(host_state: &Path) -> Result<Self, String> {
        Self::acquire_at(&host_state.join(LOCK_FILE), "storage")
    }

    /// [`Self::acquire`] for another single-instance worker's lock file
    /// (`what` names it in the refusal), with the same takeover rules.
    pub fn acquire_at(path: &Path, what: &str) -> Result<Self, String> {
        let path = path.to_path_buf();
        let pid = std::process::id();
        let record = LockRecord {
            pid,
            started: crate::mcp::hub::process_start(pid).unwrap_or_default(),
            heartbeat_ms: now_ms(),
            token: format!("{pid}-{}", now_ms()),
        };
        for _ in 0..3 {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut file) => {
                    let bytes = serde_json::to_vec(&record).map_err(|error| error.to_string())?;
                    io::Write::write_all(&mut file, &bytes).map_err(|error| error.to_string())?;
                    return Ok(Self {
                        path,
                        record,
                        lost: false,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    let held: Option<LockRecord> = fs::read(&path)
                        .ok()
                        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
                    if let Some(held) = &held {
                        let gone = owner_state(held.pid, &held.started) == Owner::Gone;
                        let stalled = now_ms().saturating_sub(held.heartbeat_ms)
                            > duration_ms(STALE_HEARTBEAT);
                        if !gone && !stalled {
                            return Err(format!("worker pid {} holds the {what} lock", held.pid));
                        }
                    }
                    // Remove the dead or stalled record and race for a fresh one.
                    crate::warn_unrecorded(
                        "take over the storage worker lock",
                        fs::remove_file(&path),
                    );
                }
                Err(error) => return Err(error.to_string()),
            }
        }
        Err(format!(
            "the {what} worker lock changed hands while taking it over"
        ))
    }

    /// Refresh the heartbeat; false (and from then on) when the lock was
    /// taken over.
    pub fn beat(&mut self) -> bool {
        if self.lost || !self.held() {
            self.lost = true;
            return false;
        }
        self.record.heartbeat_ms = now_ms();
        serde_json::to_vec(&self.record)
            .map_err(io::Error::other)
            .and_then(|bytes| write_atomically(&self.path, &bytes))
            .is_ok()
    }
}
