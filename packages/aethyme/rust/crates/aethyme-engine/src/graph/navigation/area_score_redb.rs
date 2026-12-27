//! Symbols in the scope of a change.

use super::*;

pub(super) fn area_score_redb(
    overview: &OverviewV2,
    edges: &[Edge],
    area_id: &str,
    area_name: &str,
) -> i32 {
    let files = overview
        .files
        .iter()
        .filter(|file| file.area_id.as_deref() == Some(area_id))
        .collect::<Vec<_>>();
    let source_count = files
        .iter()
        .filter(|file| matches!(file.role, FileRole::Source))
        .count() as i32;
    let config_count = files
        .iter()
        .filter(|file| matches!(file.role, FileRole::Config))
        .count() as i32;
    let doc_count = files
        .iter()
        .filter(|file| matches!(file.role, FileRole::Doc))
        .count() as i32;
    let asset_count = files
        .iter()
        .filter(|file| matches!(file.role, FileRole::Asset))
        .count() as i32;
    let test_count = files
        .iter()
        .filter(|file| matches!(file.role, FileRole::Test))
        .count() as i32;
    let unknown_count = files
        .iter()
        .filter(|file| {
            matches!(
                file.role,
                FileRole::Unknown | FileRole::Generated | FileRole::Cache | FileRole::Binary
            )
        })
        .count() as i32;

    let function_count = overview
        .functions
        .iter()
        .filter(|function| function.area_id.as_deref() == Some(area_id))
        .count() as i32;
    let class_count = overview
        .classes
        .iter()
        .filter(|class| class.area_id.as_deref() == Some(area_id))
        .count() as i32;
    let architecture_docs = overview
        .docs
        .iter()
        .filter(|doc| doc.area_id.as_deref() == Some(area_id))
        .filter(|doc| doc.doc_type == "architecture")
        .count() as i32;
    let readme_docs = overview
        .docs
        .iter()
        .filter(|doc| doc.area_id.as_deref() == Some(area_id))
        .filter(|doc| doc.doc_type == "readme")
        .count() as i32;
    let config_score = overview
        .configs
        .iter()
        .filter(|config| config.area_id.as_deref() == Some(area_id))
        .map(|config| config_weight(config.config_type.as_str()))
        .sum::<i32>();
    let entrypoint_count = edges
        .iter()
        .filter(|edge| matches!(edge.kind, EdgeKind::EntrypointFor))
        .filter(|edge| {
            area_id_for_overview_redb(overview, edge.from.as_str()).as_deref() == Some(area_id)
                || area_id_for_overview_redb(overview, edge.to.as_str()).as_deref() == Some(area_id)
        })
        .count() as i32;
    let entrypoint_score = entrypoint_count * 16;

    let code_presence_bonus =
        if source_count > 0 || function_count > 0 || class_count > 0 || config_count > 0 {
            40
        } else {
            0
        };
    let doc_score = std::cmp::min(doc_count, 4) * 2 + architecture_docs * 6 + readme_docs * 4;
    let unknown_penalty = if source_count == 0 && function_count == 0 && class_count == 0 {
        unknown_count * 2
    } else {
        unknown_count
    };
    let docs_bonus = overview
        .docs
        .iter()
        .filter(|doc| doc.path.starts_with(&format!("{area_name}/")))
        .filter(|doc| matches!(doc.doc_type.as_str(), "readme" | "architecture"))
        .count() as i32
        * 6;

    code_presence_bonus
        + source_count * 10
        + function_count * 20
        + class_count * 24
        + config_score
        + entrypoint_score
        + doc_score
        + asset_count
        + test_count * 2
        + docs_bonus
        - unknown_penalty
}

pub(super) fn subarea_score_redb(overview: &OverviewV2, area_id: &str, area_name: &str) -> i32 {
    let files = overview
        .files
        .iter()
        .filter(|file| file.path.starts_with(&format!("{area_name}/")))
        .collect::<Vec<_>>();
    let source_count = files
        .iter()
        .filter(|file| matches!(file.role, FileRole::Source))
        .count() as i32;
    let config_count = files
        .iter()
        .filter(|file| matches!(file.role, FileRole::Config))
        .count() as i32;
    let doc_count = files
        .iter()
        .filter(|file| matches!(file.role, FileRole::Doc))
        .count() as i32;
    let unknown_count = files
        .iter()
        .filter(|file| {
            matches!(
                file.role,
                FileRole::Unknown | FileRole::Generated | FileRole::Cache | FileRole::Binary
            )
        })
        .count() as i32;

    let symbol_score = overview
        .functions
        .iter()
        .filter(|function| function.area_id.as_deref() == Some(area_id))
        .count() as i32
        * 12
        + overview
            .classes
            .iter()
            .filter(|class| class.area_id.as_deref() == Some(area_id))
            .count() as i32
            * 14;

    let config_score = overview
        .configs
        .iter()
        .filter(|config| config.path.starts_with(&format!("{area_name}/")))
        .map(|config| config_weight(config.config_type.as_str()))
        .sum::<i32>();

    source_count * 8
        + config_count * 6
        + symbol_score
        + config_score
        + std::cmp::min(doc_count, 3) * 2
        - unknown_count
}

pub(super) fn select_top_redb_areas(
    candidates: Vec<(i32, RedbAreaProfile, &AreaNode)>,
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
        for (_, profile, area) in &candidates {
            if profile.code_bearing == code_bearing && !selected.contains(&area.name) {
                selected.push(area.name.clone());
                if selected.len() == limit {
                    return selected;
                }
            }
        }
    }

    if !code_bearing {
        return selected;
    }

    for (_, _, area) in candidates {
        if !selected.contains(&area.name) {
            selected.push(area.name.clone());
            if selected.len() == limit {
                break;
            }
        }
    }
    selected
}
