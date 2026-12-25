//! Which paths are ignored or owned by Aethyme.

use super::*;

/// Paths Aethyme itself writes into the checkout.
pub(super) fn is_aethyme_owned(relative: &str) -> bool {
    let first = relative.split('/').next().unwrap_or_default();
    first == ".aethyme" || first == ".git"
}

/// `.gitignore` at the root plus `.git/info/exclude`, read in-process.
///
/// A deliberately small reading of gitignore: anchoring, directory-only
/// patterns, negation and last-match-wins, for the two root-level files that
/// cover scratch directories in practice. Nested `.gitignore` files and global
/// excludes are not consulted; the failure is a warning on a file that git
/// would ignore, never silence on one it tracks.
pub(super) fn load_ignore_rules(root: &Path) -> Vec<IgnoreRule> {
    let mut rules = Vec::new();
    for file in [root.join(".git/info/exclude"), root.join(".gitignore")] {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        rules.extend(text.lines().filter_map(parse_ignore_line));
    }
    rules
}

fn parse_ignore_line(line: &str) -> Option<IgnoreRule> {
    let line = line.trim_end();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (negated, line) = match line.strip_prefix('!') {
        Some(rest) => (true, rest),
        None => (false, line),
    };
    let (directory_only, line) = match line.strip_suffix('/') {
        Some(rest) => (true, rest),
        None => (false, line),
    };
    if line.is_empty() {
        return None;
    }
    let anchored = line.starts_with('/') || line.contains('/');
    let line = line.strip_prefix('/').unwrap_or(line);
    let pattern = if anchored {
        line.to_string()
    } else {
        format!("**/{line}")
    };
    let matcher = globset::GlobBuilder::new(&pattern)
        .literal_separator(true)
        .build()
        .ok()?
        .compile_matcher();
    Some(IgnoreRule {
        matcher,
        negated,
        directory_only,
    })
}

/// Whether `relative` (a file) is ignored: the last rule matching the path or
/// any directory above it decides.
pub(super) fn ignored(rules: &[IgnoreRule], relative: &str) -> bool {
    if rules.is_empty() {
        return false;
    }
    let parts: Vec<&str> = relative.split('/').collect();
    let mut verdict = false;
    for rule in rules {
        let hit = (0..parts.len()).any(|index| {
            let is_file = index + 1 == parts.len();
            if rule.directory_only && is_file {
                return false;
            }
            rule.matcher.is_match(parts[..=index].join("/"))
        });
        if hit {
            verdict = !rule.negated;
        }
    }
    verdict
}
