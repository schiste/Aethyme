//! Route declaration patterns.

use regex::Regex;
use std::sync::OnceLock;

pub(super) struct Patterns {
    pub(super) fastapi: Regex,
    pub(super) flask: Regex,
    pub(super) express: Regex,
}

pub(super) fn patterns() -> &'static Patterns {
    static CELL: OnceLock<Patterns> = OnceLock::new();
    CELL.get_or_init(|| Patterns {
        fastapi: Regex::new(r#"@(router|app)\.(get|post|put|delete|patch)\(["']([^"']+)["']"#)
            .unwrap(),
        flask: Regex::new(r#"@app\.route\(["']([^"']+)["'].*methods=\[([^\]]+)\]"#).unwrap(),
        express: Regex::new(r#"(router|app)\.(get|post|put|delete|patch)\(["']([^"']+)["']"#)
            .unwrap(),
    })
}
