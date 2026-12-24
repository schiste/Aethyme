//! Compiled patterns the detector matches.

use regex::Regex;
use std::sync::OnceLock;

pub(super) struct Patterns {
    pub(super) components: Vec<(Regex, &'static str)>,
    pub(super) data_ui: Regex,
}

pub(super) fn patterns() -> &'static Patterns {
    static CELL: OnceLock<Patterns> = OnceLock::new();
    CELL.get_or_init(|| Patterns {
        // Component patterns match case-insensitively (re.IGNORECASE);
        // the data-ui check below is case-SENSITIVE, like the original.
        components: vec![
            (Regex::new(r"(?i)<button[^>]*>").unwrap(), "button"),
            (Regex::new(r"(?i)<input[^>]*>").unwrap(), "input"),
            (Regex::new(r"(?i)<select[^>]*>").unwrap(), "select"),
            (Regex::new(r"(?i)<form[^>]*>").unwrap(), "form"),
            (Regex::new(r"(?i)<a[^>]*href=").unwrap(), "link"),
            (Regex::new(r"(?i)<textarea[^>]*>").unwrap(), "textarea"),
        ],
        data_ui: Regex::new(r#"data-ui=["'][\w-]+"#).unwrap(),
    })
}
