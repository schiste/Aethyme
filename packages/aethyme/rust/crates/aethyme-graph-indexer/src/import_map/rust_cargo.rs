//! The crates a `Cargo.toml` declares, read without a TOML parser: only
//! `[package] name`, `[lib] name`/`path` and `[[bin]] path` matter to module
//! resolution, and each is a one-line `key = "value"` assignment.

use super::{dirname, join};

/// One package of the workspace.
#[derive(Debug, Clone)]
pub(super) struct CrateInfo {
    pub dir: String,
    /// The name `use` spells: the `[lib] name` or the package name, with `-`
    /// as `_`.
    pub name: String,
    /// Crate root files, the library first (it may not exist).
    pub roots: Vec<String>,
}

pub(super) fn parse_cargo(path: &str, bytes: &[u8]) -> Option<CrateInfo> {
    let text = String::from_utf8_lossy(bytes);
    let (mut package, mut lib_name, mut lib_path) = (None, None, None);
    let mut bins: Vec<String> = Vec::new();
    let mut section = String::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some(header) = line.strip_prefix('[') {
            section = header
                .trim_matches(|c| c == '[' || c == ']')
                .trim()
                .to_string();
        } else if let Some((key, value)) = assignment(line) {
            match (section.as_str(), key) {
                ("package", "name") => package = Some(value),
                ("lib", "name") => lib_name = Some(value),
                ("lib", "path") => lib_path = Some(value),
                ("bin", "path") => bins.push(value),
                _ => {}
            }
        }
    }
    let dir = dirname(path).to_string();
    let name = lib_name.or(package)?.replace('-', "_");
    let mut roots = vec![join(&dir, &lib_path.unwrap_or_else(|| "src/lib.rs".into()))];
    roots.push(join(&dir, "src/main.rs"));
    roots.extend(bins.iter().map(|bin| join(&dir, bin)));
    Some(CrateInfo { dir, name, roots })
}

/// `key = "value"` with a single- or double-quoted value.
fn assignment(line: &str) -> Option<(&str, String)> {
    let (key, value) = line.split_once('=')?;
    let value = value.trim();
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let inner = value[1..].split(quote).next()?;
    Some((key.trim(), inner.to_string()))
}
