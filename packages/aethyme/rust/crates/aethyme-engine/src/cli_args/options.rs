//! Reading numeric option values.

use super::*;

impl ParsedArgs {
    /// True when a boolean switch is present.
    pub fn has(&self, name: &str) -> bool {
        self.values.contains(name)
    }

    /// True when either JSON spelling is present.
    ///
    /// `--json` and `--json-output` are accepted interchangeably on
    /// every command, so a caller that guesses the wrong spelling gets
    /// machine-readable output rather than silently receiving prose.
    pub fn wants_json(&self) -> bool {
        self.has("--json") || self.has("--json-output")
    }

    /// The last value given for an option, or `None` when absent.
    ///
    /// Last-wins matches the previous `windows(2).find(...)`-style
    /// parsers for the common case and is defined rather than
    /// order-dependent for repeats.
    pub fn option(&self, name: &str) -> Option<&str> {
        self.options
            .iter()
            .rev()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// Every value given for a repeatable option, in order.
    pub fn options(&self, name: &str) -> Vec<&str> {
        self.options
            .iter()
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
            .collect()
    }
}
