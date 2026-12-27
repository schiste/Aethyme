//! The client side of the daemon socket.

use super::*;

impl RuntimeBundlePaths {
    pub fn managed_root(&self) -> &Path {
        &self.managed_root
    }

    pub fn bundle_name(&self) -> &str {
        &self.bundle_name
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn router_path(&self) -> &Path {
        &self.router_path
    }
}
