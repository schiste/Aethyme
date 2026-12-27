//! Area and configuration anchors for explaining a repository.

use super::*;

pub(super) fn explain_repo_area_anchors(map: &RepositoryMap, limit: usize) -> Vec<Anchor> {
    let mut anchors = Vec::new();
    for area in &map.areas {
        let mut score = 2;
        let lower = area.name.to_ascii_lowercase();
        if lower == "src"
            || lower == "app"
            || lower == "packages"
            || lower == "services"
            || lower == "tools"
            || lower.contains("engine")
        {
            score += 5;
        }
        let files = map
            .files
            .iter()
            .filter(|file| file.area_id.as_deref() == Some(area.id.as_str()))
            .count() as i32;
        let code = map
            .functions
            .iter()
            .filter(|function| function.area_id.as_deref() == Some(area.id.as_str()))
            .count() as i32;
        score += files.min(3) + code.min(3);
        anchors.push((
            score,
            Anchor::new(
                AnchorKind::Folder,
                &area.name,
                None::<String>,
                "top-level area",
            ),
        ));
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

pub(super) fn explain_repo_area_anchors_redb(overview: &OverviewV2, limit: usize) -> Vec<Anchor> {
    let mut anchors = Vec::new();
    for area in &overview.areas {
        let mut score = 2;
        let lower = area.name.to_ascii_lowercase();
        if lower == "src"
            || lower == "app"
            || lower == "packages"
            || lower == "services"
            || lower == "tools"
            || lower.contains("engine")
        {
            score += 5;
        }
        let files = overview
            .files
            .iter()
            .filter(|file| file.area_id.as_deref() == Some(area.id.as_str()))
            .count() as i32;
        let code = overview
            .functions
            .iter()
            .filter(|function| function.area_id.as_deref() == Some(area.id.as_str()))
            .count() as i32;
        score += files.min(3) + code.min(3);
        anchors.push((
            score,
            Anchor::new(
                AnchorKind::Folder,
                &area.name,
                None::<String>,
                "top-level area",
            ),
        ));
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

pub(super) fn explain_repo_config_anchors(map: &RepositoryMap, limit: usize) -> Vec<Anchor> {
    let mut anchors = Vec::new();
    for config in map.configs.iter().filter(|config| config.value.is_none()) {
        let score = match config.config_type.as_str() {
            "manifest" | "project" => 6,
            "runtime" => 5,
            _ => 3,
        };
        anchors.push((
            score,
            Anchor::new(
                AnchorKind::File,
                &config.path,
                Some(&config.path),
                format!("{} config", config.config_type),
            ),
        ));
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

pub(super) fn explain_repo_config_anchors_redb(overview: &OverviewV2, limit: usize) -> Vec<Anchor> {
    let mut anchors = Vec::new();
    for config in &overview.configs {
        let score = match config.config_type.as_str() {
            "manifest" | "project" => 6,
            "runtime" => 5,
            _ => 3,
        };
        anchors.push((
            score,
            Anchor::new(
                AnchorKind::File,
                &config.path,
                Some(&config.path),
                format!("{} config", config.config_type),
            ),
        ));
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
