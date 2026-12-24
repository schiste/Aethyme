//! Text consumers of removed invocations.

use super::*;

/// Return forbidden command references in canonical text consumers.
pub fn find_text_consumer_violations(
    checks: &[(PathBuf, &'static [&'static str])],
) -> BTreeMap<String, Vec<String>> {
    let mut violations: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (path, forbidden_patterns) in checks {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let mut hits: Vec<String> = Vec::new();
        for line in text.lines() {
            let normalized = line.trim().to_ascii_lowercase();
            for pattern in *forbidden_patterns {
                if !line.contains(pattern) {
                    continue;
                }
                if REMOVAL_MARKERS
                    .iter()
                    .any(|marker| normalized.contains(marker))
                {
                    continue;
                }
                hits.push((*pattern).to_string());
            }
        }
        if !hits.is_empty() {
            violations.insert(path.display().to_string(), hits);
        }
    }
    violations
}
