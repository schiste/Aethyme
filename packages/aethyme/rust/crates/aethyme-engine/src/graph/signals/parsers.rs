//! Scores and levels.

use super::*;

pub(super) fn parser_visibility(map: &RepositoryMap) -> SignalAssessment {
    let source_files = map
        .files
        .iter()
        .filter(|file| matches!(file.role, FileRole::Source | FileRole::Test))
        .collect::<Vec<_>>();
    let supported_sources = source_files
        .iter()
        .filter(|file| {
            file.language
                .as_deref()
                .map(is_supported_language)
                .unwrap_or(false)
        })
        .count();
    let semantic_files = source_files
        .iter()
        .filter(|file| {
            map.functions
                .iter()
                .any(|function| function.file_id == file.id)
                || map.classes.iter().any(|class| class.file_id == file.id)
                || map
                    .edges
                    .iter()
                    .any(|edge| edge.from == file.id && is_signal_extraction_edge(&edge.kind))
        })
        .count();

    let support_bonus = ratio_scaled(supported_sources, source_files.len(), 55);
    let semantic_bonus = ratio_scaled(semantic_files, source_files.len(), 35);
    let score = clamp_score(10 + support_bonus + semantic_bonus);

    SignalAssessment {
        score,
        level: signal_level(score).to_string(),
        evidence: vec![
            format!(
                "supported source files: {supported_sources}/{}",
                source_files.len()
            ),
            format!(
                "source files with semantic extraction: {semantic_files}/{}",
                source_files.len()
            ),
            format!(
                "total extracted functions/classes: {}",
                map.functions.len() + map.classes.len()
            ),
        ],
    }
}

pub(super) fn parser_visibility_redb(ctx: &RedbSignalContext) -> SignalAssessment {
    let source_files = ctx
        .files
        .iter()
        .filter(|file| matches!(file.role, FileRole::Source | FileRole::Test))
        .collect::<Vec<_>>();
    let supported_sources = source_files
        .iter()
        .filter(|file| {
            file.language
                .as_deref()
                .map(is_supported_language)
                .unwrap_or(false)
        })
        .count();
    let semantic_files = source_files
        .iter()
        .filter(|file| {
            ctx.functions
                .iter()
                .any(|function| function.file_id.as_str() == file.id)
                || ctx
                    .classes
                    .iter()
                    .any(|class| class.file_id.as_str() == file.id)
                || ctx.edges.iter().any(|edge| {
                    edge.from.as_str() == file.id && is_signal_extraction_edge(&edge.kind)
                })
        })
        .count();

    let support_bonus = ratio_scaled(supported_sources, source_files.len(), 55);
    let semantic_bonus = ratio_scaled(semantic_files, source_files.len(), 35);
    let score = clamp_score(10 + support_bonus + semantic_bonus);

    SignalAssessment {
        score,
        level: signal_level(score).to_string(),
        evidence: vec![
            format!(
                "supported source files: {supported_sources}/{}",
                source_files.len()
            ),
            format!(
                "source files with semantic extraction: {semantic_files}/{}",
                source_files.len()
            ),
            format!(
                "total extracted functions/classes: {}",
                ctx.functions.len() + ctx.classes.len()
            ),
        ],
    }
}
