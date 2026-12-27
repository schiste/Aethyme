//! The client side of the daemon socket.

use super::*;

impl RuntimeBundlePin {
    pub fn bundle_name(&self) -> &str {
        &self.bundle_name
    }

    pub fn managed_root(&self) -> &Path {
        &self.managed_root
    }

    pub fn pin_path(&self) -> &Path {
        &self.path
    }

    pub fn file(&self) -> &File {
        &self.file
    }
}
