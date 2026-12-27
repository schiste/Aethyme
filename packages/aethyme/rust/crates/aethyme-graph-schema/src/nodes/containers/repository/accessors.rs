//! Field accessors of [`Repository`].

use super::Repository;

impl Repository {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn root_path(&self) -> &str {
        &self.root_path
    }

    pub fn vcs(&self) -> &str {
        &self.vcs
    }
}
