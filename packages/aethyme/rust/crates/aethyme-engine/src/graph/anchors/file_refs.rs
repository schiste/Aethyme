//! Area and configuration anchors for explaining a repository.

use super::*;

/// Extract file-path-like references from task text and resolve them against the graph.
///
/// Scans for tokens containing a `.` followed by a known source extension (ts, js, py, rs, etc.).
/// Matches against file basenames in the graph.  Returns file anchors plus their parent area anchors.
pub(super) fn file_reference_anchors(
    map: &RepositoryMap,
    task: &TaskInput,
    limit: usize,
) -> Vec<Anchor> {
    const EXTENSIONS: &[&str] = &[
        ".ts", ".tsx", ".js", ".jsx", ".py", ".rs", ".go", ".java", ".rb", ".gd", ".cs", ".cpp",
        ".c", ".h", ".hpp", ".swift", ".kt",
    ];

    // Extract tokens that look like file references (contain a dot + known extension).
    // Split on whitespace first to preserve path separators within tokens.
    let mut file_refs: Vec<String> = Vec::new();
    for token in task.raw.split_whitespace() {
        let lowered = token.to_ascii_lowercase();
        // Strip trailing punctuation (commas, colons, etc.)
        let cleaned = lowered.trim_end_matches(|c: char| {
            c.is_ascii_punctuation() && c != '.' && c != '/' && c != '-' && c != '_'
        });
        if EXTENSIONS.iter().any(|ext| cleaned.ends_with(ext))
            && !file_refs.contains(&cleaned.to_string())
        {
            file_refs.push(cleaned.to_string());
        }
    }

    if file_refs.is_empty() {
        return Vec::new();
    }

    let mut anchors = Vec::new();
    let mut seen_areas: Vec<String> = Vec::new();

    for file_ref in &file_refs {
        let ref_basename = file_ref.rsplit('/').next().unwrap_or(file_ref);

        for file in &map.files {
            let file_lower = file.path.to_ascii_lowercase();
            let file_basename = file_lower.rsplit('/').next().unwrap_or(&file_lower);

            // Score: exact basename match > path-contains match
            let score = if file_basename == ref_basename {
                300 // highest priority — exact filename match
            } else if file_lower.ends_with(file_ref.as_str()) {
                280 // full relative path match
            } else if file_lower.contains(ref_basename) {
                200 // basename appears somewhere in path
            } else {
                continue;
            };

            anchors.push((
                score,
                Anchor::new(
                    AnchorKind::File,
                    &file.path,
                    Some(&file.path),
                    format!("file reference from task text ({})", file_ref),
                ),
            ));

            // Also anchor on the file's parent area
            if let Some(area_id) = &file.area_id
                && !seen_areas.contains(area_id)
                && let Some(area) = map.areas.iter().find(|a| &a.id == area_id)
            {
                seen_areas.push(area_id.clone());
                anchors.push((
                    score - 10, // slightly lower than the file itself
                    Anchor::new(
                        AnchorKind::Folder,
                        &area.name,
                        None::<String>,
                        format!("area containing referenced file ({})", file_ref),
                    ),
                ));
            }
        }
    }

    anchors.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| left.1.id.cmp(&right.1.id))
    });
    anchors.truncate(limit);
    anchors.into_iter().map(|(_, anchor)| anchor).collect()
}

pub(super) fn file_reference_anchors_redb(
    overview: &OverviewV2,
    task: &TaskInput,
    limit: usize,
) -> Vec<Anchor> {
    const EXTENSIONS: &[&str] = &[
        ".ts", ".tsx", ".js", ".jsx", ".py", ".rs", ".go", ".java", ".rb", ".gd", ".cs", ".cpp",
        ".c", ".h", ".hpp", ".swift", ".kt",
    ];

    let mut file_refs: Vec<String> = Vec::new();
    for token in task.raw.split_whitespace() {
        let lowered = token.to_ascii_lowercase();
        let cleaned = lowered.trim_end_matches(|c: char| {
            c.is_ascii_punctuation() && c != '.' && c != '/' && c != '-' && c != '_'
        });
        if EXTENSIONS.iter().any(|ext| cleaned.ends_with(ext)) {
            let cleaned = cleaned.to_string();
            if !file_refs.contains(&cleaned) {
                file_refs.push(cleaned);
            }
        }
    }

    if file_refs.is_empty() {
        return Vec::new();
    }

    let mut anchors = Vec::new();
    let mut seen_areas: Vec<String> = Vec::new();

    for file_ref in &file_refs {
        let ref_basename = file_ref.rsplit('/').next().unwrap_or(file_ref);

        for file in &overview.files {
            let file_lower = file.path.to_ascii_lowercase();
            let file_basename = file_lower.rsplit('/').next().unwrap_or(&file_lower);

            let score = if file_basename == ref_basename {
                300
            } else if file_lower.ends_with(file_ref.as_str()) {
                280
            } else if file_lower.contains(ref_basename) {
                200
            } else {
                continue;
            };

            anchors.push((
                score,
                Anchor::new(
                    AnchorKind::File,
                    &file.path,
                    Some(&file.path),
                    format!("file reference from task text ({})", file_ref),
                ),
            ));

            if let Some(area_id) = &file.area_id
                && !seen_areas.contains(area_id)
                && let Some(area) = overview.areas.iter().find(|area| &area.id == area_id)
            {
                seen_areas.push(area_id.clone());
                anchors.push((
                    score - 10,
                    Anchor::new(
                        AnchorKind::Folder,
                        &area.name,
                        None::<String>,
                        format!("area containing referenced file ({})", file_ref),
                    ),
                ));
            }
        }
    }

    anchors.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| left.1.id.cmp(&right.1.id))
    });
    anchors.truncate(limit);
    anchors.into_iter().map(|(_, anchor)| anchor).collect()
}

pub(super) fn wants_area_anchor(task: &TaskInput) -> bool {
    ["area", "component", "module", "folder", "directory"]
        .iter()
        .any(|needle| task.normalized.contains(needle))
}

pub(super) fn candidate_queries(task: &TaskInput) -> Vec<String> {
    let mut queries = Vec::new();
    for token in task
        .normalized
        .split(|character: char| !character.is_alphanumeric() && character != '_')
    {
        let cleaned = token.trim().to_ascii_lowercase();
        if cleaned.len() < 3 {
            continue;
        }
        if STOP_WORDS.contains(&cleaned.as_str()) {
            continue;
        }
        if !queries.contains(&cleaned) {
            queries.push(cleaned);
        }
    }
    queries
}
