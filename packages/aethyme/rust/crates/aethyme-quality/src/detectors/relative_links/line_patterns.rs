//! Patterns for machine-specific paths.

use regex::Regex;
use std::sync::OnceLock;

pub(super) fn patterns() -> &'static Vec<(Regex, &'static str)> {
    static CELL: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    CELL.get_or_init(|| {
        vec![
            (Regex::new(r"/home/[\w/.-]+").unwrap(), "Linux home path"),
            (Regex::new(r"/Users/[\w/.-]+").unwrap(), "macOS home path"),
            (Regex::new(r"C:\\[\w\\.-]+").unwrap(), "Windows path"),
            (Regex::new(r"/var/[\w/.-]+").unwrap(), "System path"),
            (Regex::new(r"/tmp/[\w/.-]+").unwrap(), "Temp path"),
        ]
    })
}
