//! Field accessors of [`ConfigValue`].

use super::ConfigValue;
use crate::NodeId;
use crate::common::SourceRange;

impl ConfigValue {
    pub fn enclosing_non_code_file_id(&self) -> &NodeId {
        &self.enclosing_non_code_file_id
    }

    pub fn config_path(&self) -> &str {
        &self.config_path
    }

    pub fn value_hash(&self) -> &str {
        &self.value_hash
    }

    pub fn source_range(&self) -> SourceRange {
        self.source_range
    }
}
