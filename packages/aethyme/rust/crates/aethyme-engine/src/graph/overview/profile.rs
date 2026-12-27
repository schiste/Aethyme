//! Path classification.

use super::*;

pub(super) fn area_profile(map: &RepositoryMap, area_id: &str) -> AreaProfile {
    let source_count = map
        .files
        .iter()
        .filter(|file| file.area_id.as_deref() == Some(area_id))
        .filter(|file| matches!(file.role, FileRole::Source))
        .count();
    let function_count = map
        .functions
        .iter()
        .filter(|function| function.area_id.as_deref() == Some(area_id))
        .count();
    let class_count = map
        .classes
        .iter()
        .filter(|class| class.area_id.as_deref() == Some(area_id))
        .count();
    let entrypoint_count = map
        .edges
        .iter()
        .filter(|edge| matches!(edge.kind, EdgeKind::EntrypointFor))
        .filter(|edge| {
            map.area_id_for_target(&edge.from).as_deref() == Some(area_id)
                || map.area_id_for_target(&edge.to).as_deref() == Some(area_id)
        })
        .count();
    AreaProfile {
        code_bearing: source_count > 0
            || function_count > 0
            || class_count > 0
            || entrypoint_count > 0,
    }
}

pub(super) fn select_top_areas(
    candidates: Vec<(i32, AreaProfile, String)>,
    limit: usize,
    code_bearing: bool,
) -> Vec<String> {
    let matching_count = candidates
        .iter()
        .filter(|(_, profile, _)| profile.code_bearing == code_bearing)
        .count();
    let prefer_matching = matching_count >= limit;

    let mut selected = Vec::new();
    if prefer_matching {
        for (_, profile, name) in &candidates {
            if profile.code_bearing == code_bearing && !selected.contains(name) {
                selected.push(name.clone());
                if selected.len() == limit {
                    return selected;
                }
            }
        }
    }

    if !code_bearing {
        return selected;
    }

    for (_, _, name) in candidates {
        if !selected.contains(&name) {
            selected.push(name);
            if selected.len() == limit {
                break;
            }
        }
    }
    selected
}

pub(super) fn overview_doc_bonus(map: &RepositoryMap, area_name: &str) -> i32 {
    map.docs
        .iter()
        .filter(|doc| doc.path.starts_with(&format!("{area_name}/")))
        .filter(|doc| matches!(doc.doc_type.as_str(), "readme" | "architecture"))
        .count() as i32
        * 6
}
