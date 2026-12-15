//! The part of a `Cargo.toml` or `composer.json` that decides how files
//! resolve. Two manifests with the same signature resolve every file alike, so
//! a version bump, a dependency edit or a comment is not a resolution change.

use super::{file_name, json_of};

/// Whether `path` is a manifest whose resolution fields [`manifest_signature`]
/// can compare.
pub fn is_signed_manifest(path: &str) -> bool {
    matches!(file_name(path), "Cargo.toml" | "composer.json")
}

/// The resolution-relevant fields of a manifest, canonical; `None` when the
/// manifest cannot be parsed, which callers treat as "changed".
pub fn manifest_signature(path: &str, bytes: &[u8]) -> Option<String> {
    if file_name(path) == "composer.json" {
        let manifest = json_of(bytes)?;
        let psr4 = |section: &str| {
            manifest
                .pointer(&format!("/{section}/psr-4"))
                .map(|value| value.to_string())
                .unwrap_or_default()
        };
        return Some(format!("{}\n{}", psr4("autoload"), psr4("autoload-dev")));
    }
    cargo_signature(&String::from_utf8_lossy(bytes))
}

/// Resolution fields of a `Cargo.toml`, read line by line. A line that is
/// neither a header, an assignment, a comment nor inside an open array or
/// string makes the manifest unparseable.
fn cargo_signature(text: &str) -> Option<String> {
    let mut fields: Vec<String> = Vec::new();
    let mut section = String::new();
    let mut open: Option<(Option<String>, String)> = None;
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if let Some((key, collected)) = open.as_mut() {
            collected.push_str(line);
            if collected.matches('[').count() <= collected.matches(']').count() {
                if let Some(key) = key {
                    fields.push(format!("{key}={collected}"));
                }
                open = None;
            }
            continue;
        }
        if line.is_empty() {
            continue;
        }
        if let Some(header) = line.strip_prefix('[') {
            let header = header.strip_suffix(']')?;
            section = header.trim_matches(['[', ']']).trim().to_string();
            continue;
        }
        let (key, value) = line.split_once('=')?;
        let (key, value) = (key.trim(), value.trim());
        let relevant = matches!(
            (section.as_str(), key),
            ("package", "name")
                | ("lib", "name" | "path")
                | ("bin", "name" | "path")
                | ("workspace", "members" | "exclude")
        );
        let key = relevant.then(|| format!("{section}.{key}"));
        if value.starts_with('[') && value.matches('[').count() > value.matches(']').count() {
            open = Some((key, value.to_string()));
        } else if let Some(key) = key {
            fields.push(format!("{key}={value}"));
        }
    }
    open.is_none().then(|| fields.join("\n"))
}
