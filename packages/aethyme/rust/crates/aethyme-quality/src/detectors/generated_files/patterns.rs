//! Compiled patterns the detector matches.

use super::INDICATOR_SOURCES;
use regex::Regex;
use std::sync::OnceLock;

pub(super) struct Patterns {
    pub(super) indicators: Vec<Regex>,
    pub(super) name_patterns: Vec<Regex>,
}

pub(super) fn patterns() -> &'static Patterns {
    static CELL: OnceLock<Patterns> = OnceLock::new();
    CELL.get_or_init(|| Patterns {
        indicators: INDICATOR_SOURCES
            .iter()
            .map(|src| Regex::new(&format!("(?i){src}")).unwrap())
            .collect(),
        name_patterns: vec![
            Regex::new(r"\.g\.dart$").unwrap(),
            Regex::new(r"\.generated\.(ts|js)$").unwrap(),
            Regex::new(r"_pb2\.py$").unwrap(),
            Regex::new(r"\.pb\.go$").unwrap(),
            Regex::new(r"migrations/versions/.*\.py$").unwrap(),
        ],
    })
}
