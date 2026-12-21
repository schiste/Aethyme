//! Signals used only for opt-in native search, never for governance or access.
use super::*;

pub(super) fn terms(q: &str) -> Vec<&str> {
    const STOP: &[&str] = &[
        "an", "the", "what", "which", "how", "why", "when", "where", "who", "does", "do", "is",
        "am", "are", "be", "been", "was", "were", "will", "would", "might", "should", "could",
        "can", "my", "our", "we", "you", "it", "its", "of", "and", "or", "to", "for", "from", "in",
        "on", "by", "me", "with", "without", "but", "get", "got", "have", "has", "at", "as",
        "that", "this", "them", "they", "their", "there", "than", "if", "just", "so", "see",
        "about", "after", "before", "still", "need", "another",
    ];
    let mut result = Vec::new();
    for word in q.split(|c: char| !c.is_alphanumeric()) {
        if word.len() < 2 || STOP.contains(&word) {
            continue;
        }
        let word = stem(word);
        if !result.contains(&word) {
            result.push(word);
        }
        if result.len() == 16 {
            break;
        }
    }
    if result.is_empty() {
        result.push(q);
    }
    result
}

pub(super) fn score(item: &Item, q: &str, words: &[&str], scan: &native_scan::Scan) -> usize {
    let title = item.title.to_lowercase();
    let body = item.text.to_lowercase();
    let file = item
        .path
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_lowercase();
    if title == q {
        return 49;
    }
    if title.contains(q) {
        return 45;
    }
    if words.len() > 1 && body.contains(q) {
        return 40;
    }
    let mut weight = 0;
    let mut hits = 0;
    for (i, term) in words.iter().enumerate() {
        let in_title = item.title != item.path && title.contains(term);
        let in_body = body.contains(term);
        let in_file = file.contains(term);
        if in_title || in_body || in_file {
            hits += 1;
            let idf = 1
                + ((scan.files_read + 1) / (scan.frequencies[i] + 1))
                    .max(1)
                    .ilog2() as usize;
            weight += idf
                * (3 + usize::from(in_title) * 3 + usize::from(in_file) * 2 + usize::from(in_body));
        }
    }
    if hits < words.len().min(2) {
        0
    } else {
        let length = (body.len() / 1024 + 1).ilog2() as usize;
        (weight * 8 / (8 + length) / words.len().max(3)).clamp(1, 39)
    }
}

pub(super) fn stem(word: &str) -> &str {
    if word.len() > 4 && !word.ends_with("ss") && !word.ends_with("us") {
        word.strip_suffix('s').unwrap_or(word)
    } else {
        word
    }
}

/// Use the same query as a direct brief when the prompt stands on its own.
/// Count distinct searchable terms after removing filler and splitting paths.
pub fn focused_prompt(prompt: &str) -> Option<String> {
    let request = prompt.chars().take(500).collect::<String>();
    (terms(&request.to_lowercase()).len() >= 4).then_some(request)
}
