//! Disagreements between declared classifications.

use super::*;

/// Report declared areas whose expected paths the change never touches.
///
/// `area_paths` maps an area to the patterns that area is expected to live in;
/// an area absent from the map is simply not checked, so a repository only pays
/// for the areas it has bothered to describe.
pub fn classification_conflicts(
    facts: &ChangeFacts,
    area_paths: &BTreeMap<String, Vec<String>>,
) -> Vec<ClassificationConflict> {
    if facts.classification.is_empty() {
        return Vec::new();
    }
    let mut conflicts = Vec::new();
    for area in &facts.classification.areas {
        let Some(patterns) = area_paths.get(area) else {
            continue;
        };
        let matched = facts
            .paths
            .iter()
            .any(|path| patterns.iter().any(|pattern| path_matches(pattern, path)));
        if !matched {
            // Name the paths that are actually there, capped: an operator needs
            // enough to recognise the change, not the whole diff.
            let contradicted_by = facts.paths.iter().take(5).cloned().collect();
            conflicts.push(ClassificationConflict {
                declared_area: area.clone(),
                contradicted_by,
            });
        }
    }
    conflicts
}
