//! Path classification.

use super::*;

pub(super) fn area_score(map: &RepositoryMap, area_id: &str, area_name: &str) -> i32 {
    let files = map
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

    let function_count = map
        .functions
        .iter()
        .filter(|function| function.area_id.as_deref() == Some(area_id))
        .count() as i32;

    let class_count = map
        .classes
        .iter()
        .filter(|class| class.area_id.as_deref() == Some(area_id))
        .count() as i32;

    let architecture_docs = map
        .docs
        .iter()
        .filter(|doc| doc.area_id.as_deref() == Some(area_id))
        .filter(|doc| doc.doc_type == "architecture")
        .count() as i32;
    let readme_docs = map
        .docs
        .iter()
        .filter(|doc| doc.area_id.as_deref() == Some(area_id))
        .filter(|doc| doc.doc_type == "readme")
        .count() as i32;

    let config_score = map
        .configs
        .iter()
        .filter(|config| config.value.is_none())
        .filter(|config| config.area_id.as_deref() == Some(area_id))
        .map(|config| config_weight(config.config_type.as_str()))
        .sum::<i32>();

    let entrypoint_score = map
        .edges
        .iter()
        .filter(|edge| matches!(edge.kind, EdgeKind::EntrypointFor))
        .filter(|edge| {
            map.area_id_for_target(&edge.from).as_deref() == Some(area_id)
                || map.area_id_for_target(&edge.to).as_deref() == Some(area_id)
        })
        .count() as i32
        * 16;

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
    let docs_bonus = overview_doc_bonus(map, area_name);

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

pub(super) fn subarea_score(map: &RepositoryMap, area_id: &str, area_name: &str) -> i32 {
    let files = map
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

    let symbol_score = map
        .functions
        .iter()
        .filter(|function| function.area_id.as_deref() == Some(area_id))
        .count() as i32
        * 12
        + map
            .classes
            .iter()
            .filter(|class| class.area_id.as_deref() == Some(area_id))
            .count() as i32
            * 14;

    let config_score = map
        .configs
        .iter()
        .filter(|config| config.value.is_none())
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
