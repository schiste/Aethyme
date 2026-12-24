use super::*;

/// Split a `sh -c` string that is one simple command: words, single quotes
/// and double quotes without expansions, optionally behind `exec`. Any
/// other shell syntax (operators, redirections, expansions, globs,
/// assignments, comments, escapes) gives `None`: such a string is not read.
pub fn simple_command(text: &str) -> Option<Vec<String>> {
    const SPECIAL: &[char] = &[
        ';', '&', '|', '<', '>', '(', ')', '$', '`', '\\', '*', '?', '[', ']', '{', '}', '~', '#',
        '!', '\n', '\r',
    ];
    let mut words: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => {
                if in_word {
                    words.push(std::mem::take(&mut current));
                    in_word = false;
                }
            }
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(inner) => current.push(inner),
                        None => return None,
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('$' | '`' | '\\' | '!') | None => return None,
                        Some(inner) => current.push(inner),
                    }
                }
            }
            other if SPECIAL.contains(&other) => return None,
            other => {
                in_word = true;
                current.push(other);
            }
        }
    }
    if in_word {
        words.push(current);
    }
    if words.first().map(String::as_str) == Some("exec") {
        words.remove(0);
    }
    // `NAME=value cmd` is an assignment prefix: not read.
    if words.first().is_none_or(|word| word.contains('=')) {
        return None;
    }
    Some(words)
}
