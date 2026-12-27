//! Reading numeric option values.

use super::*;

impl ParsedArgs {
    /// Parse a numeric option, rejecting unparseable values.
    ///
    /// The previous behaviour of `.ok().and_then(|s| s.parse().ok())
    /// .unwrap_or(DEFAULT)` meant `--budget-ms abc` silently used the
    /// default, so an agent could believe it had bounded a query it had
    /// not. A malformed value is now an error.
    pub fn parse_number<T>(&self, command: &str, name: &str) -> Result<Option<T>, String>
    where
        T: std::str::FromStr,
    {
        let Some(raw) = self.option(name) else {
            return Ok(None);
        };
        raw.parse::<T>()
            .map(Some)
            .map_err(|_| format!("usage: {command}: flag {name} expects a number, got {raw:?}"))
    }
}
