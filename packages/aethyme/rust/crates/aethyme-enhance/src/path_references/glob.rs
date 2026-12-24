//! Glob matching of referenced paths.

use super::*;

pub(in crate::path_references) fn is_glob(path: &str) -> bool {
    path.contains(['*', '?', '['])
}

/// `*` and `?` match within one path segment; `**` matches any number of
/// segments. Enough for the patterns these files hold; `[...]` classes are
/// treated literally.
pub(in crate::path_references) fn glob_match(pattern: &str, path: &str) -> bool {
    fn segments(pattern: &[&str], path: &[&str]) -> bool {
        match pattern.split_first() {
            None => path.is_empty(),
            Some((&"**", rest)) => (0..=path.len()).any(|skip| segments(rest, &path[skip..])),
            Some((head, rest)) => path.split_first().is_some_and(|(segment, tail)| {
                segment_match(head, segment) && segments(rest, tail)
            }),
        }
    }
    fn segment_match(pattern: &str, text: &str) -> bool {
        let pattern: Vec<char> = pattern.chars().collect();
        let text: Vec<char> = text.chars().collect();
        let (mut p, mut t, mut star, mut mark) = (0, 0, None, 0);
        while t < text.len() {
            if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
                p += 1;
                t += 1;
            } else if p < pattern.len() && pattern[p] == '*' {
                star = Some(p);
                mark = t;
                p += 1;
            } else if let Some(position) = star {
                p = position + 1;
                mark += 1;
                t = mark;
            } else {
                return false;
            }
        }
        pattern[p..].iter().all(|c| *c == '*')
    }
    let pattern: Vec<&str> = pattern.split('/').collect();
    let path: Vec<&str> = path.split('/').collect();
    segments(&pattern, &path)
}
