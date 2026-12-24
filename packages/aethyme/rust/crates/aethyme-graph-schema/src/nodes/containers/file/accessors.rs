//! Field accessors of [`File`].

use super::File;

impl File {
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn language(&self) -> &str {
        &self.language
    }

    pub fn byte_size(&self) -> u64 {
        self.byte_size
    }

    pub fn content_hash(&self) -> &str {
        &self.content_hash
    }
}
