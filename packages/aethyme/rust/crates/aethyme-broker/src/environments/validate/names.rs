//! Valid names, ranks and engines.

use crate::environments::spec::ProfileSpec;

/// `[a-z][a-z0-9_-]{0,31}`: names become hostnames, lease keys and
/// environment-variable suffixes, so they stay in the intersection of all three.
pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some('a'..='z'))
        && name.len() <= 32
        && chars.all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-'))
}

pub(super) fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some('A'..='Z' | 'a'..='z' | '_'))
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The suffix a component contributes to `AETHYME_ENV_PORT_<SUFFIX>`.
pub fn env_suffix(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// Effective rank per profile: explicit `rank`, else declaration order.
pub fn effective_rank(index: usize, profile: &ProfileSpec) -> u32 {
    profile.rank.unwrap_or(index as u32)
}
