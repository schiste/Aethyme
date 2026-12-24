//! Configuration and detection of a replaced executable.

use super::{
    DEFAULT_LINGER, DEFAULT_TICK, ExecutableStamp, ExecutableWatch, LINGER_ENV, SupervisorConfig,
    TICK_ENV,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

impl SupervisorConfig {
    pub fn new(root: PathBuf) -> Self {
        let read = |name: &str| {
            std::env::var(name)
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
        };
        Self {
            root,
            linger: read(LINGER_ENV)
                .map(Duration::from_secs)
                .unwrap_or(DEFAULT_LINGER),
            tick: read(TICK_ENV)
                .map(Duration::from_millis)
                .unwrap_or(DEFAULT_TICK)
                .max(Duration::from_millis(10)),
            executable: std::env::current_exe().ok(),
        }
    }
}

impl ExecutableStamp {
    fn read(path: &Path) -> Option<Self> {
        let metadata = fs::metadata(path).ok()?;
        Some(Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            file: {
                use std::os::unix::fs::MetadataExt;
                (metadata.dev(), metadata.ino())
            },
        })
    }
}

impl ExecutableWatch {
    pub fn new(path: &Path) -> Option<Self> {
        Some(Self {
            path: path.to_path_buf(),
            started: ExecutableStamp::read(path)?,
            candidate: None,
        })
    }

    /// True once the file differs from the one started and has settled.
    pub fn replaced(&mut self) -> bool {
        let now = ExecutableStamp::read(&self.path).filter(|stamp| *stamp != self.started);
        let settled = now.is_some() && now == self.candidate;
        self.candidate = now;
        settled
    }
}
