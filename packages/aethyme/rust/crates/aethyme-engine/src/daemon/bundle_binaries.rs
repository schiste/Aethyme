//! The client side of the daemon socket.

use super::*;

impl RuntimeBundlePaths {
    pub fn engine_path(&self) -> &Path {
        &self.engine_path
    }

    pub fn router_sha256(&self) -> &str {
        &self.router_sha256
    }

    pub fn engine_sha256(&self) -> &str {
        &self.engine_sha256
    }
}
