//! The source revision and tree digest of the indexed source.

use super::*;

impl IndexerContext {
    /// Bind indexing output to one exact source revision.  The plain
    /// constructor remains useful for library callers that are indexing an
    /// uncommitted filesystem snapshot; authoritative graph refreshes should
    /// use this method before writing coverage artifacts.
    pub fn with_source_revision(
        mut self,
        source_revision: &str,
    ) -> Result<Self, IndexerContextError> {
        if source_revision.is_empty() {
            return Err(IndexerContextError::EmptySourceRevision);
        }
        self.source_revision = Some(source_revision.into());
        Ok(self)
    }

    pub fn with_source_tree_digest(
        mut self,
        source_tree_digest: &str,
    ) -> Result<Self, IndexerContextError> {
        if source_tree_digest.is_empty() {
            return Err(IndexerContextError::EmptySourceTreeDigest);
        }
        self.source_tree_digest = Some(source_tree_digest.into());
        Ok(self)
    }

    pub fn source_revision(&self) -> Option<&str> {
        self.source_revision.as_deref()
    }

    pub fn source_tree_digest(&self) -> Option<&str> {
        self.source_tree_digest.as_deref()
    }
}
