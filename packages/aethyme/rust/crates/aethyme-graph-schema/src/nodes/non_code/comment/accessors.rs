//! Field accessors of [`Comment`].

use super::Comment;
use super::CommentTag;
use crate::NodeId;

impl Comment {
    pub fn target_statement_id(&self) -> Option<&NodeId> {
        self.target_statement_id.as_ref()
    }

    pub fn start_line(&self) -> u32 {
        self.start_line
    }

    pub fn tag(&self) -> CommentTag {
        self.tag
    }

    pub fn text_hash(&self) -> &str {
        &self.text_hash
    }
}
