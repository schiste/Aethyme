//! Compiled patterns the detector matches.

use regex::Regex;
use std::sync::OnceLock;

pub(super) struct Patterns {
    pub(super) jsx_strings: Vec<Regex>,
    pub(super) skips: Vec<Regex>,
    pub(super) code_chars: Regex,
}

pub(super) fn patterns() -> &'static Patterns {
    static CELL: OnceLock<Patterns> = OnceLock::new();
    CELL.get_or_init(|| Patterns {
        jsx_strings: vec![
            Regex::new(r">\s*([A-Z][a-zA-Z\s]{10,})\s*<").unwrap(),
            Regex::new(r#"placeholder=["']([^"']{10,})["']"#).unwrap(),
            Regex::new(r#"title=["']([^"']{10,})["']"#).unwrap(),
            Regex::new(r#"aria-label=["']([^"']{10,})["']"#).unwrap(),
        ],
        skips: vec![
            Regex::new(r#"t\(["']"#).unwrap(),
            Regex::new(r"i18n\.").unwrap(),
            Regex::new(r"\$t\(").unwrap(),
            Regex::new(r"formatMessage").unwrap(),
        ],
        code_chars: Regex::new(r"[{}()\[\]]").unwrap(),
    })
}
