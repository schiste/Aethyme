//! Reading numeric option values.

use super::*;

impl ParsedArgs {
    /// Positional arguments in the order they appeared.
    pub fn positionals(&self) -> &[String] {
        &self.positionals
    }

    /// The nth positional, if present.
    pub fn positional(&self, index: usize) -> Option<&String> {
        self.positionals.get(index)
    }

    /// Reject surplus positionals so a typo'd extra argument cannot be
    /// silently ignored.
    pub fn expect_max_positionals(&self, command: &str, max: usize) -> Result<(), String> {
        if self.positionals.len() > max {
            return Err(format!(
                "usage: {command}: expected at most {max} positional argument(s), got {} ({})",
                self.positionals.len(),
                self.positionals.join(", ")
            ));
        }
        Ok(())
    }
}
