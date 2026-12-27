//! Which areas and files to start with.

use super::*;

// ── Helpers ─────────────────────────────────────────────────────────

/// Read the first N lines of a file. Returns None if the file can't be read.
pub(super) fn read_file_header(
    root: &Path,
    relative_path: &str,
    max_lines: usize,
) -> Option<String> {
    let content = fs::read_to_string(root.join(relative_path)).ok()?;
    let lines: Vec<&str> = content.lines().take(max_lines).collect();
    if lines.is_empty() {
        return None;
    }
    Some(lines.join("\n"))
}

/// Find the root README file, preferring README.md over nested READMEs.
pub(super) fn find_root_readme(map: &RepositoryMap) -> Option<String> {
    // Prefer root-level README.md
    let root_readme = map.files.iter().find(|f| {
        !f.path.contains('/')
            && (f.path.eq_ignore_ascii_case("README.md")
                || f.path.eq_ignore_ascii_case("README")
                || f.path.eq_ignore_ascii_case("README.txt")
                || f.path.eq_ignore_ascii_case("README.rst"))
    });
    if let Some(f) = root_readme {
        return Some(f.path.clone());
    }
    // Fall back to snapshot readme_path
    map.snapshot.readme_path.clone()
}

/// Extract description from C-style doc comments (/** ... */), Rust (///), or # comments.
pub(super) fn extract_doc_comment(content: &str) -> Option<String> {
    let lines: Vec<&str> = content.lines().collect();

    // Skip leading boilerplate to find the first doc comment
    let start = lines.iter().position(|l| {
        let t = l.trim();
        t.starts_with("/**") || t.starts_with("///") || t.starts_with("\"\"\"")
    })?;

    let mut desc_lines = Vec::new();

    if lines[start].trim().starts_with("///") {
        // Rust-style /// comments
        for line in &lines[start..] {
            let t = line.trim();
            if t.starts_with("///") {
                let text = t.trim_start_matches('/').trim();
                if !text.is_empty() {
                    desc_lines.push(text);
                }
            } else {
                break;
            }
            if desc_lines.len() >= 2 {
                break;
            }
        }
    } else {
        // C-style /** ... */ or /* ... */
        for line in &lines[start..] {
            let t = line.trim();
            if t == "/**" || t == "/*" {
                continue;
            }
            if t.starts_with("*/") {
                break;
            }
            let text = t.trim_start_matches('*').trim();
            if !text.is_empty() && !text.starts_with('@') && !text.starts_with("\\") {
                desc_lines.push(text);
            }
            if desc_lines.len() >= 2 {
                break;
            }
        }
    }

    if desc_lines.is_empty() {
        return None;
    }
    Some(desc_lines.join(" "))
}

/// Extract Python/Ruby module-level docstring (triple-quoted or =begin).
pub(super) fn extract_module_docstring(content: &str) -> Option<String> {
    let lines: Vec<&str> = content.lines().collect();

    // Find triple-quote docstring after boilerplate
    let start = lines.iter().position(|l| {
        let t = l.trim();
        t.starts_with("\"\"\"") || t.starts_with("'''")
    })?;

    let quote = if lines[start].trim().starts_with("\"\"\"") {
        "\"\"\""
    } else {
        "'''"
    };
    let mut desc_lines = Vec::new();

    // Check for single-line docstring: """text"""
    let first = lines[start].trim().trim_start_matches(quote);
    if first.ends_with(quote) {
        return Some(first.trim_end_matches(quote).trim().to_string());
    }
    if !first.is_empty() {
        desc_lines.push(first);
    }

    for line in &lines[start + 1..] {
        let t = line.trim();
        if t.contains(quote) {
            break;
        }
        if !t.is_empty() {
            desc_lines.push(t);
        }
        if desc_lines.len() >= 2 {
            break;
        }
    }

    if desc_lines.is_empty() {
        return None;
    }
    Some(desc_lines.join(" "))
}
