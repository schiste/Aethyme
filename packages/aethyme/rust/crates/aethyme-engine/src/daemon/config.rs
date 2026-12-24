//! The client side of the daemon socket.

use super::*;

impl DaemonConfig {
    pub fn new(repo: PathBuf) -> Self {
        Self {
            repo,
            idle_timeout: Duration::from_secs(DEFAULT_IDLE_TIMEOUT_SECONDS),
        }
    }

    pub fn with_idle_timeout(mut self, timeout: Duration) -> Self {
        self.idle_timeout = timeout;
        self
    }
}
