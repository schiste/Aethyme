//! Reading size tiers and matching paths.

use super::*;

impl SizeTier {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "trivial" => Some(Self::Trivial),
            "normal" => Some(Self::Normal),
            "large" => Some(Self::Large),
            _ => None,
        }
    }
}

pub(super) fn matching(patterns: &[impl AsRef<str>], paths: &[&str]) -> Vec<String> {
    paths
        .iter()
        .filter(|path| {
            patterns
                .iter()
                .any(|pattern| path_matches(pattern.as_ref(), path))
        })
        .map(|path| path.to_string())
        .collect()
}
