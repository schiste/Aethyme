//! The folders a pass may look at.

use super::*;

/// The roots one pass reads, every one an exact path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roots {
    pub home: PathBuf,
    pub agent_temp: PathBuf,
    pub volume: PathBuf,
    /// Aethyme host cache directories (excluded wherever they lie).
    pub host_caches: Vec<PathBuf>,
    /// The user every directory under the agent temp root must belong to
    /// (this process's effective user).
    pub owner_uid: u32,
}

impl Roots {
    pub fn resolve(policy: &Policy) -> Result<Self, String> {
        let home = match &policy.roots.home {
            Some(home) => home.clone(),
            None => std::env::var_os("HOME")
                .filter(|home| !home.is_empty())
                .map(PathBuf::from)
                .ok_or("HOME is not set and janitor.toml names no [roots] home")?,
        };
        if !home.is_absolute() {
            return Err("the janitor's home root must be absolute".into());
        }
        let (_, caches) = crate::host_state::host_directory_candidates();
        let mut host_caches: Vec<PathBuf> = caches
            .into_iter()
            .chain(crate::host_state::default_host_cache_dir())
            .map(|path| std::fs::canonicalize(&path).unwrap_or(path))
            .collect();
        host_caches.sort();
        host_caches.dedup();
        Ok(Self {
            agent_temp: policy
                .roots
                .agent_temp
                .clone()
                .unwrap_or_else(|| default_agent_temp(uid())),
            volume: policy
                .roots
                .volume
                .clone()
                .unwrap_or_else(|| PathBuf::from("/")),
            home,
            host_caches,
            owner_uid: uid(),
        })
    }

    pub fn caches(&self) -> PathBuf {
        self.home.join("Library/Caches")
    }

    pub fn derived_data(&self) -> PathBuf {
        self.home.join("Library/Developer/Xcode/DerivedData")
    }
}
