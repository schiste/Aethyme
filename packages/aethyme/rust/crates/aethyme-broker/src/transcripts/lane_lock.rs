//! The lock that lets one archiving pass run at a time.

use super::*;

impl LaneLock {
    /// `None` when another process holds it.
    pub fn try_acquire(host_dir: &Path) -> io::Result<Option<Self>> {
        ensure_private_directory(host_dir)?;
        let path = host_dir.join(LOCK_FILE);
        let file = crate::file_lock::open_lock_file(&path)?;
        crate::host_state::protect_host_state_path(&path, false)?;
        let Some(lock) = crate::file_lock::ExclusiveFileLock::try_acquire(file)? else {
            return Ok(None);
        };
        lock.record_holder(&format!(
            "pid={} started_ms={}\n",
            std::process::id(),
            now_ms()
        ))?;
        Ok(Some(Self { _lock: lock }))
    }

    /// The holder line the current or last holder wrote.
    pub fn recorded_holder(host_dir: &Path) -> Option<String> {
        fs::read_to_string(host_dir.join(LOCK_FILE))
            .ok()
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
    }
}
