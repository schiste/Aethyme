//! Evidence from task text.

use super::*;

/// PR numbers written in a task: `PR #1122`, `PR1122`, `pr-1122`,
/// `pull request 1122`, or a bare `#1122`.
pub fn pr_numbers_in_task(task: &str) -> BTreeSet<i64> {
    let lower = task.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let at_word_start = |index: usize| index == 0 || !bytes[index - 1].is_ascii_alphanumeric();
    let skip = |mut index: usize, separators: &[u8]| {
        while index < bytes.len() && separators.contains(&bytes[index]) {
            index += 1;
        }
        index
    };
    let mut found = BTreeSet::new();
    for index in 0..bytes.len() {
        let digits_from = if bytes[index] == b'#' {
            Some(index + 1)
        } else if bytes[index..].starts_with(b"pull request") && at_word_start(index) {
            Some(skip(index + b"pull request".len(), b" #"))
        } else if bytes[index..].starts_with(b"pr") && at_word_start(index) {
            Some(skip(index + 2, b" #-_"))
        } else {
            None
        };
        let Some(start) = digits_from else {
            continue;
        };
        let end = start
            + bytes[start..]
                .iter()
                .take_while(|byte| byte.is_ascii_digit())
                .count();
        if end == start || (end < bytes.len() && bytes[end].is_ascii_alphabetic()) {
            continue;
        }
        if let Some(number) = std::str::from_utf8(&bytes[start..end])
            .ok()
            .and_then(|digits| digits.parse::<i64>().ok())
            .filter(|number| *number > 0)
        {
            found.insert(number);
        }
    }
    found
}

// Bound text work independently of user-controlled description length. This
// is lexical evidence only: never infer incident ownership or block an edit.
pub(super) fn task_evidence(task: &str) -> (BTreeSet<String>, Vec<String>) {
    let mut characters = task.chars();
    let bounded: String = characters.by_ref().take(8192).collect();
    let truncated = characters.next().is_some();
    let paths = bounded
        .split_whitespace()
        .filter_map(|word| {
            let path = word.trim_matches(['`', '\'', '"', '(', ')', '[', ']', ',', ';', ':']);
            let path = path.strip_prefix("./").unwrap_or(path);
            if !path.contains('/')
                || path.contains("://")
                || path.starts_with('/')
                || path.contains('\\')
                || path.split('/').any(|part| matches!(part, ".." | "." | ""))
                || !path.rsplit('/').next().is_some_and(|name| {
                    name.split_once('.')
                        .is_some_and(|(stem, extension)| !stem.is_empty() && !extension.is_empty())
                })
            {
                return None;
            }
            Some(path.to_owned())
        })
        .take(64)
        .collect();
    let words = bounded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    (paths, if truncated { Vec::new() } else { words })
}

/// Compare the same bounded task text used for duplicate-work evidence.
pub(crate) fn matching_task_descriptions(mine: &str, theirs: &str) -> bool {
    let (_, mine) = task_evidence(mine);
    let (_, theirs) = task_evidence(theirs);
    matching_task_words(&mine, &theirs)
}

pub(super) fn matching_task_words(mine: &[String], theirs: &[String]) -> bool {
    mine.len() >= 4 && mine == theirs
}
