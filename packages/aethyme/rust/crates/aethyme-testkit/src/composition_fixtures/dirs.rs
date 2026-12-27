//! Where a case keeps each tree and contribution.

use std::path::PathBuf;

use super::{BaseRef, CaseInput};

impl CaseInput {
    pub(super) fn tree_dir(&self, name: &str) -> PathBuf {
        self.dir.join("trees").join(name)
    }

    pub(super) fn result_dir(&self, id: &str) -> PathBuf {
        self.dir.join("contributions").join(id)
    }

    pub(super) fn base_dir(&self, id: &str) -> PathBuf {
        match &self.contribution(id).base {
            BaseRef::Tree(name) => self.tree_dir(name),
            BaseRef::Contribution(base) => self.result_dir(base),
        }
    }
}
