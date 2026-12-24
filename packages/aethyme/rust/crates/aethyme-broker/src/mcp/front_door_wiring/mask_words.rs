use super::*;

// ---------------------------------------------------------------------------
// Masking, for the diff only

pub(super) const SECRET_WORDS: [&str; 6] =
    ["token", "key", "secret", "password", "auth", "credential"];

pub(super) fn secretive(flag: &str) -> bool {
    let lower = flag.to_ascii_lowercase();
    SECRET_WORDS.iter().any(|word| lower.contains(word))
}

/// `--name` made of letters, digits and dashes, starting with a letter.
pub(super) fn long_flag_name(name: &str) -> bool {
    name.strip_prefix("--").is_some_and(|rest| {
        rest.chars()
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic())
            && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// Exactly a flag name: `--name` or `-` plus one letter.
pub(super) fn strict_flag(text: &str) -> bool {
    long_flag_name(text)
        || text
            .strip_prefix('-')
            .is_some_and(|rest| rest.len() == 1 && rest.chars().all(|c| c.is_ascii_alphabetic()))
}
