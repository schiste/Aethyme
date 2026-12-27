//! Recording which cache entries an environment uses.

use super::{CacheUses, USES_FILE, io};
use crate::environments::exec::DriverError;
use crate::environments::lifecycle::Lifecycle;
use std::path::{Path, PathBuf};

impl Lifecycle {
    /// Start an environment's use record empty: present means "known".
    pub(in crate::environments) fn record_cache_uses(&self, env_id: &str, entries: Vec<PathBuf>) {
        crate::warn_unrecorded(
            "record cache uses",
            self.write_cache_uses(env_id, &CacheUses { entries }),
        );
    }

    fn write_cache_uses(&self, env_id: &str, uses: &CacheUses) -> std::io::Result<()> {
        let directory = super::super::logs::environment_directory(&self.root, env_id)
            .ok_or_else(|| std::io::Error::other("not an environment id"))?;
        std::fs::create_dir_all(&directory)?;
        let bytes = serde_json::to_vec(uses).map_err(std::io::Error::other)?;
        std::fs::write(directory.join(USES_FILE), bytes)
    }

    /// Record a use before relying on the entry. A failure fails the step:
    /// an unrecorded use is one prune could evict.
    pub(super) fn add_cache_use(&self, env_id: &str, entry: &Path) -> Result<(), DriverError> {
        let mut uses = super::super::logs::environment_directory(&self.root, env_id)
            .and_then(|d| std::fs::read(d.join(USES_FILE)).ok())
            .and_then(|bytes| serde_json::from_slice::<CacheUses>(&bytes).ok())
            .unwrap_or_default();
        if !uses.entries.iter().any(|e| e == entry) {
            uses.entries.push(entry.to_path_buf());
        }
        self.write_cache_uses(env_id, &uses)
            .map_err(io("record a cache use"))
    }
}
