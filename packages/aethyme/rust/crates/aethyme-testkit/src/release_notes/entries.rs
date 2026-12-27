//! Reading the two documents into sections keyed by version.

use std::collections::BTreeMap;

/// Split a document into `(key, body)` pairs at level-2 headings, where
/// `key` returns the version a heading names (or `None` for other headings,
/// which end the previous section without starting a new one).
fn sections(text: &str, key: impl Fn(&str) -> Option<String>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut current: Option<(String, Vec<&str>)> = None;
    let mut in_fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        }
        if !in_fence && line.starts_with("## ") {
            if let Some((version, body)) = current.take() {
                out.insert(version, body.join("\n").trim().to_string());
            }
            current = key(line).map(|version| (version, Vec::new()));
            continue;
        }
        if let Some((_, body)) = current.as_mut() {
            body.push(line);
        }
    }
    if let Some((version, body)) = current {
        out.insert(version, body.join("\n").trim().to_string());
    }
    out
}

/// CHANGELOG entries keyed by version: `## [X.Y.Z] - <date>`. The
/// `[Unreleased]` entry is not a release and is skipped.
pub fn changelog_entries(changelog: &str) -> BTreeMap<String, String> {
    sections(changelog, |line| {
        let rest = line.strip_prefix("## [")?;
        let (version, tail) = rest.split_once(']')?;
        (tail.starts_with(" - ") && version != "Unreleased").then(|| version.to_string())
    })
}

/// UPGRADING sections keyed by version: `## vX.Y.Z`.
pub fn upgrading_sections(upgrading: &str) -> BTreeMap<String, String> {
    sections(upgrading, |line| {
        let version = line.strip_prefix("## v")?.trim();
        (!version.is_empty()
            && version
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'))
        .then(|| version.to_string())
    })
}
