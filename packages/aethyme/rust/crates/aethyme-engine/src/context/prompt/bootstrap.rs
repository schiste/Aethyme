//! Which areas and files to start with.

use super::*;

/// Generic bootstrap file name patterns (language-agnostic).
const BOOTSTRAP_NAMES: &[&str] = &[
    // Generic
    "Bootstrap",
    "bootstrap",
    "Setup",
    "setup",
    "startup",
    "Startup",
    "init",
    "Init",
    "Application",
    "application",
    "Kernel",
    "kernel",
    "Server",
    "server",
    // DI / service containers
    "Services",
    "services",
    "Container",
    "container",
    // App entry orchestration
    "App",
    "Main",
];

/// Import/require keywords across languages.
const IMPORT_KEYWORDS: &[&str] = &[
    // PHP
    "require",
    "include",
    "require_once",
    "include_once",
    // JS/TS
    "import ",
    "require(",
    // Python
    "from ",
    "import ",
    // Go
    "import ",
    // Rust
    "use ",
    "mod ",
    // Ruby
    "require ",
    "require_relative ",
    // Java/Kotlin
    "import ",
];

/// Find bootstrap/initialization files by tracing imports from entry points.
/// Language-agnostic: works across PHP, JS, Python, Go, Rust, Ruby.
pub(super) fn find_bootstrap_chain(
    root: &Path,
    map: &RepositoryMap,
    root_sources: &[&str],
) -> Vec<String> {
    let mut chain = Vec::new();

    // Check root entry points for references to bootstrap-named files
    for src in root_sources.iter().take(4) {
        if let Ok(content) = fs::read_to_string(root.join(src)) {
            for line in content.lines() {
                let trimmed = line.trim();
                // Does this line contain an import/require keyword?
                let has_import = IMPORT_KEYWORDS.iter().any(|kw| trimmed.contains(kw));
                if !has_import {
                    continue;
                }

                // Does it reference a bootstrap-named file?
                for pattern in BOOTSTRAP_NAMES {
                    if trimmed.contains(pattern)
                        && let Some(file) = extract_import_path(trimmed)
                        && !chain.contains(&file)
                    {
                        chain.push(file);
                    }
                }
            }
        }
        if !chain.is_empty() {
            break;
        }
    }

    // Also scan for well-known bootstrap files in the repo (depth <= 1)
    for file in &map.files {
        let name = file.path.rsplit('/').next().unwrap_or(&file.path);
        let stem = name.split('.').next().unwrap_or(name);
        let is_bootstrap = BOOTSTRAP_NAMES
            .iter()
            .any(|p| stem == *p || stem.contains(p));
        let shallow = file.path.matches('/').count() <= 1;
        let not_test = !file.path.contains("test")
            && !file.path.contains("spec")
            && !file.path.contains("mock")
            && !file.path.contains("fixture");

        if is_bootstrap && shallow && not_test {
            let entry = format!("`{}`", file.path);
            if !chain.iter().any(|c| c.contains(&file.path)) {
                chain.push(entry);
            }
        }
    }

    chain.truncate(5);
    chain
}

/// Extract a file path from an import/require line (language-agnostic).
fn extract_import_path(line: &str) -> Option<String> {
    // Single-quoted path: require '/path/to/file'
    if let Some(path) = extract_between(line, "'", "'") {
        let clean = path.trim_start_matches("./").trim_start_matches('/');
        if clean.contains('/') || clean.contains('.') {
            return Some(format!("`{clean}`"));
        }
    }
    // Double-quoted path: require "/path/to/file"
    if let Some(path) = extract_between(line, "\"", "\"") {
        let clean = path.trim_start_matches("./").trim_start_matches('/');
        if clean.contains('/') || clean.contains('.') {
            return Some(format!("`{clean}`"));
        }
    }
    // Python: from x.y.z import ... → x/y/z
    if line.trim().starts_with("from ") {
        let parts: Vec<&str> = line.trim().splitn(3, ' ').collect();
        if parts.len() >= 2 {
            let module = parts[1].replace('.', "/");
            if module.contains('/') {
                return Some(format!("`{module}`"));
            }
        }
    }
    None
}

/// Extract text between two delimiters (first occurrence).
fn extract_between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = text.find(open)? + open.len();
    let rest = &text[start..];
    let end = rest.find(close)?;
    Some(&rest[..end])
}
