//! Holder records that let waiters size their wait.

use super::{COALESCE_WAIT, HOLDER_MARGIN_MS, HolderGuard, HolderRecord};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(in crate::environments) fn holder_path(holders: &Path, key: &str) -> PathBuf {
    holders.join(format!("{:x}.json", Sha256::digest(key.as_bytes())))
}

impl Drop for HolderGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            crate::warn_unrecorded("remove a cache holder record", std::fs::remove_file(path));
        }
    }
}

impl HolderRecord {
    pub(super) fn hold(holders: &Path, key: &str, hold_for: Duration) -> HolderGuard {
        let path = holder_path(holders, key);
        let record = HolderRecord {
            pid: std::process::id(),
            until_ms: super::super::activity::now_ms()
                .saturating_add(i64::try_from(hold_for.as_millis()).unwrap_or(i64::MAX)),
        };
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| {
                std::fs::write(
                    &path,
                    serde_json::to_vec(&record).map_err(std::io::Error::other)?,
                )
            });
        match written {
            Ok(()) => HolderGuard(Some(path)),
            Err(error) => {
                crate::warn_unrecorded("record a cache holder", Err::<(), _>(error));
                HolderGuard(None)
            }
        }
    }
}

/// How long to wait for `key`: [`COALESCE_WAIT`], or until a live holder's
/// recorded deadline (plus a margin) when that is later.
pub fn coalesce_wait(holders: &Path, key: &str, now_ms: i64) -> Duration {
    let holder = std::fs::read(holder_path(holders, key))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<HolderRecord>(&bytes).ok());
    match holder {
        Some(holder)
            if holder.until_ms > now_ms
                && crate::blockers::process_alive(i64::from(holder.pid)) =>
        {
            let remaining = holder
                .until_ms
                .saturating_sub(now_ms)
                .saturating_add(HOLDER_MARGIN_MS);
            COALESCE_WAIT.max(Duration::from_millis(remaining as u64))
        }
        _ => COALESCE_WAIT,
    }
}
