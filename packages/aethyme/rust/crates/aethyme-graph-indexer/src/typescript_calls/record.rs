//! Recording one call site.

use super::*;

impl CallCollector<'_> {
    pub(in crate::typescript_calls) fn record(
        &mut self,
        target: String,
        byte_offset: usize,
        kind_tag: &str,
    ) {
        let line = self.line_index.line_at(byte_offset);
        self.calls.entry(target).or_default().push(EdgeSite {
            line,
            is_in_branch: false,
            is_in_loop: false,
            kind_tag: kind_tag.into(),
        });
    }
}
