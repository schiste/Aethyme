//! The attribution trailer block.

use super::*;

impl Attribution {
    /// Every identity slot filled by the broker. The floor this module
    /// degrades to, and what a repo with no configured user still gets.
    pub fn broker_only() -> Self {
        Self {
            author: Identity::broker(),
            committer: Identity::broker(),
            coauthors: vec![],
        }
    }

    /// The trailer block appended to the commit message, including the
    /// blank line that separates trailers from the body. Empty when there
    /// is nobody to credit beyond the author and committer.
    pub fn trailer_block(&self) -> String {
        if self.coauthors.is_empty() {
            return String::new();
        }
        let lines: Vec<String> = self
            .coauthors
            .iter()
            .map(|id| format!("Co-Authored-By: {}", id.render()))
            .collect();
        format!("\n\n{}", lines.join("\n"))
    }
}
