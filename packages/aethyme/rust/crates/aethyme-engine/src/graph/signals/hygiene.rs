//! Scores and levels.

use super::*;

pub(super) fn config_hygiene(map: &RepositoryMap) -> SignalAssessment {
    let operational_configs = map
        .configs
        .iter()
        .filter(|config| config.value.is_none())
        .filter(|config| is_operational_config(config.path.as_str(), config.config_type.as_str()))
        .collect::<Vec<_>>();
    let linked_configs = operational_configs
        .iter()
        .filter(|config| {
            config.area_id.is_some()
                || map.edges.iter().any(|edge| {
                    edge.from == config.id
                        && matches!(edge.kind, EdgeKind::Configures | EdgeKind::EntrypointFor)
                })
        })
        .count();

    let mut families_by_area = BTreeMap::<String, BTreeSet<String>>::new();
    for config in &operational_configs {
        let area_key = config.area_id.clone().unwrap_or_else(|| "repo".to_string());
        families_by_area
            .entry(area_key)
            .or_default()
            .insert(config_family_key(
                config.config_type.as_str(),
                config.path.as_str(),
            ));
    }
    let duplicate_families = operational_configs.len().saturating_sub(
        families_by_area
            .values()
            .map(|families| families.len())
            .sum::<usize>(),
    );
    let noisy_configs = map
        .configs
        .iter()
        .filter(|config| config.value.is_none())
        .count()
        .saturating_sub(operational_configs.len());

    let linked_bonus = ratio_scaled(linked_configs, operational_configs.len(), 35);
    let duplicate_penalty = (duplicate_families.min(5) as i32) * 8;
    let noisy_penalty = (noisy_configs.min(8) as i32) * 3;
    let score = clamp_score(50 + linked_bonus - duplicate_penalty - noisy_penalty);

    SignalAssessment {
        score,
        level: signal_level(score).to_string(),
        evidence: vec![
            format!("operational configs: {}", operational_configs.len()),
            format!(
                "linked configs: {linked_configs}/{}",
                operational_configs.len()
            ),
            format!("duplicate config families: {duplicate_families}"),
        ],
    }
}

pub(super) fn config_hygiene_redb(ctx: &RedbSignalContext) -> SignalAssessment {
    let operational_configs = ctx
        .configs
        .iter()
        .filter(|config| config.value.is_none())
        .filter(|config| is_operational_config(config.path.as_str(), config.config_type.as_str()))
        .collect::<Vec<_>>();
    let linked_configs = operational_configs
        .iter()
        .filter(|config| {
            config.area_id.is_some()
                || ctx.edges.iter().any(|edge| {
                    edge.from.as_str() == config.id
                        && matches!(edge.kind, EdgeKind::Configures | EdgeKind::EntrypointFor)
                })
        })
        .count();

    let mut families_by_area = BTreeMap::<String, BTreeSet<String>>::new();
    for config in &operational_configs {
        let area_key = config.area_id.clone().unwrap_or_else(|| "repo".to_string());
        families_by_area
            .entry(area_key)
            .or_default()
            .insert(config_family_key(
                config.config_type.as_str(),
                config.path.as_str(),
            ));
    }
    let duplicate_families = operational_configs.len().saturating_sub(
        families_by_area
            .values()
            .map(|families| families.len())
            .sum::<usize>(),
    );
    let noisy_configs = ctx.configs.len().saturating_sub(operational_configs.len());

    let linked_bonus = ratio_scaled(linked_configs, operational_configs.len(), 35);
    let duplicate_penalty = (duplicate_families.min(5) as i32) * 8;
    let noisy_penalty = (noisy_configs.min(8) as i32) * 3;
    let score = clamp_score(50 + linked_bonus - duplicate_penalty - noisy_penalty);

    SignalAssessment {
        score,
        level: signal_level(score).to_string(),
        evidence: vec![
            format!("operational configs: {}", operational_configs.len()),
            format!(
                "linked configs: {linked_configs}/{}",
                operational_configs.len()
            ),
            format!("duplicate config families: {duplicate_families}"),
        ],
    }
}
