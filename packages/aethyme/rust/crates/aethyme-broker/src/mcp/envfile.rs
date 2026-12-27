//! `KEY=VALUE` environment files, read without a shell.
//!
//! A server started through `sh -c '. ./.env && exec server'` costs a shell
//! and runs whatever the file contains. Here the file is data: one assignment
//! per line, `#` comments, an optional `export ` prefix, and single or double
//! quotes. Nothing is expanded: `$HOME` stays the five characters `$HOME`, and
//! a backtick is a backtick. Errors name the line, never the value, because
//! these files hold credentials.

mod value;

use value::parse_value;

/// One parse failure: the 1-based line and what was wrong with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvFileError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for EnvFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

/// Whether `name` is a portable environment variable name.
pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(first) if first == '_' || first.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

/// Parse `text` into ordered assignments. A later assignment to the same name
/// replaces the earlier one, as sourcing the file would.
pub fn parse(text: &str) -> Result<Vec<(String, String)>, EnvFileError> {
    let mut assignments: Vec<(String, String)> = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line_number = index + 1;
        let fail = |message: &str| EnvFileError {
            line: line_number,
            message: message.to_string(),
        };
        let line = raw.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line
            .strip_prefix("export")
            .filter(|rest| rest.starts_with([' ', '\t']))
            .map(str::trim_start)
            .unwrap_or(line);
        let Some((name, rest)) = line.split_once('=') else {
            return Err(fail("expected NAME=VALUE"));
        };
        let name = name.trim_end();
        if !valid_name(name) {
            return Err(fail("invalid variable name"));
        }
        let value = parse_value(rest).map_err(fail)?;
        assignments.retain(|(existing, _)| existing != name);
        assignments.push((name.to_string(), value));
    }
    Ok(assignments)
}
