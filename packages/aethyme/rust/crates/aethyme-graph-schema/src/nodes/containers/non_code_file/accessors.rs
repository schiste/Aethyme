//! Field accessors of [`NonCodeFile`].

use super::NonCodeFile;
use super::NonCodeFormat;
use crate::NodeId;

impl NonCodeFile {
    pub fn id(&self) -> &NodeId {
        &self.id
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn format(&self) -> &NonCodeFormat {
        &self.format
    }
}
