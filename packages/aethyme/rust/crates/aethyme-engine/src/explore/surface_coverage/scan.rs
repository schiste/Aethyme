//! Modification times of the store and its fragments.

use super::*;

pub(in crate::explore) fn collect_surface_flow_paths(
    root: &Path,
    include_hidden: bool,
) -> Vec<String> {
    let mut out = Vec::new();
    if !root.is_dir() {
        return out;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        if out.len() >= SURFACE_FLOW_MAX_SCANNED_PATHS {
            break;
        }
        let Ok(entries) = std::fs::read_dir(path) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let file_name = entry.file_name().to_string_lossy().to_string();
            if path.is_dir() {
                if include_hidden || !SURFACE_FLOW_IGNORED_DIRS.contains(&file_name.as_str()) {
                    stack.push(path);
                }
                continue;
            }
            if let Ok(relative) = path.strip_prefix(root) {
                out.push(normalized_path(relative));
            }
            if out.len() >= SURFACE_FLOW_MAX_SCANNED_PATHS {
                break;
            }
        }
    }
    out.sort();
    out
}

pub(in crate::explore) fn collect_surface_flow_semantic_hits(
    root: &Path,
    relative_paths: &[String],
) -> Vec<SurfaceSemanticHit> {
    let mut hits = Vec::new();
    if !root.is_dir() {
        return hits;
    }
    for relative in relative_paths {
        let path = root.join(relative);
        let Some(bytes) = read_file_prefix(&path, SURFACE_FLOW_MAX_FRAGMENT_BYTES) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
        let terms: Vec<&'static str> = SURFACE_FLOW_SEMANTIC_TERMS
            .iter()
            .copied()
            .filter(|term| text.contains(term))
            .collect();
        if !terms.is_empty() {
            hits.push(SurfaceSemanticHit {
                path: relative.clone(),
                terms,
            });
        }
    }
    hits.sort_by(|a, b| a.path.cmp(&b.path));
    hits
}

pub(in crate::explore) fn read_file_prefix(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut limited = file.by_ref().take(max_bytes);
    let mut bytes = Vec::new();
    limited.read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

pub(in crate::explore) fn semantic_path_matches(
    hits: &[SurfaceSemanticHit],
    semantic_terms: &[&'static str],
) -> Vec<String> {
    if semantic_terms.is_empty() {
        return Vec::new();
    }
    let mut matches: Vec<String> = hits
        .iter()
        .filter(|hit| hit.terms.iter().any(|term| semantic_terms.contains(term)))
        .map(|hit| hit.path.clone())
        .collect();
    matches.sort_by(
        |a, b| match surface_hint_priority(a).cmp(&surface_hint_priority(b)) {
            std::cmp::Ordering::Equal => a.cmp(b),
            other => other,
        },
    );
    matches
}
