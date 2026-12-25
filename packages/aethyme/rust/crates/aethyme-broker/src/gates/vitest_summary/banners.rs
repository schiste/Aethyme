//! Run banners and failure headings.

use super::*;

pub(super) fn is_run_banner(line: &str) -> bool {
    line.trim_start()
        .strip_prefix("RUN  v")
        .is_some_and(starts_with_digit)
}

/// `⎯⎯⎯ Failed Tests 2 ⎯⎯⎯` or `⎯⎯⎯ Failed Suites 1 ⎯⎯⎯`.
pub(super) fn is_failed_heading(line: &str) -> bool {
    let text = line.trim_matches(RULE).trim();
    ["Failed Suites ", "Failed Tests "]
        .iter()
        .any(|title| text.strip_prefix(title).and_then(parse_count).is_some())
}

/// The position in a divider such as `⎯⎯⎯[1/2]⎯`, printed after each error.
pub(super) fn error_number(line: &str) -> Option<u64> {
    let (number, total) = line
        .strip_prefix(RULE)?
        .trim_matches(RULE)
        .strip_prefix('[')?
        .strip_suffix(']')?
        .split_once('/')?;
    parse_count(total)?;
    parse_count(number)
}

pub(super) fn has_environment_text(line: &str) -> bool {
    super::super::contains_environment_error(&line.to_ascii_lowercase())
}
