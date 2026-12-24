//! Which formatters were found.

use super::FormatFixer;

impl FormatFixer {
    pub(super) fn tools_for(&self, language: &str) -> Option<&Vec<&'static str>> {
        self.available_tools
            .iter()
            .find(|(name, _)| *name == language)
            .map(|(_, tools)| tools)
    }

    /// Port of `get_formatter_info`.
    pub fn get_formatter_info(&self) -> Vec<(&'static str, Vec<&'static str>)> {
        self.available_tools.clone()
    }
}
