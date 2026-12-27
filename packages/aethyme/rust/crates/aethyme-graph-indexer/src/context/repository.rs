//! The repository and engine a context describes.

use super::*;

impl IndexerContext {
    pub fn repo_name(&self) -> &str {
        &self.repo_name
    }

    pub fn repo_root(&self) -> &std::path::Path {
        &self.repo_root
    }

    pub fn engine_version(&self) -> &str {
        &self.engine_version
    }
}
