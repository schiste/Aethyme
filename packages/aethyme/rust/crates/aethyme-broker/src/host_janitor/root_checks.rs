//! Which roots are trusted.

use super::*;

impl Roots {
    pub fn cargo(&self) -> PathBuf {
        self.home.join(".cargo")
    }

    /// Why the agent temp root's scratchpad directory `s/` (with the root
    /// above it) may not be trusted, if it may not; `missing` included.
    pub(super) fn scratch_root_distrust(&self) -> Option<&'static str> {
        scratch::untrusted_directory(&self.agent_temp, self.owner_uid)
            .or_else(|| scratch::untrusted_directory(&self.agent_temp.join("s"), self.owner_uid))
    }

    pub(super) fn is_host_cache(&self, path: &Path) -> bool {
        let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.host_caches.contains(&real)
    }
}
