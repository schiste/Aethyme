//! Field accessors of [`Package`].

use super::Package;

impl Package {
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn manifest_path(&self) -> &str {
        &self.manifest_path
    }

    pub fn manifest_kind(&self) -> &str {
        &self.manifest_kind
    }
}
