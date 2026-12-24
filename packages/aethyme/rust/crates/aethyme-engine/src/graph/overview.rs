use crate::context_pack::{DependencyEdge, ImpactItem, RepoOverview};
use crate::graph::signals::evaluate_graph_signals;
use crate::map::RepositoryMap;
use crate::model::edge::{EdgeKind, edge_kind_label};
use crate::model::file::FileRole;

mod config;
mod links;
mod paths;
mod profile;
mod scores;
mod seed;
use config::config_score;
pub(super) use config::{config_family_key, config_is_overview_eligible, config_weight};
pub use links::{overview_dependencies, overview_impact};
pub(super) use paths::{is_code_like_path, is_doc_like_path};
use profile::{area_profile, overview_doc_bonus, select_top_areas};
use scores::{area_score, subarea_score};
pub(super) use seed::overview_seed;
pub use seed::repo_overview_seed;

pub fn build_repo_overview(map: &RepositoryMap, navigation_order: &[String]) -> RepoOverview {
    let signals = evaluate_graph_signals(map);
    let code_area_limit = if signals.boundary_clarity.score < 55 {
        2
    } else {
        3
    };
    let reference_area_limit = if signals.parser_visibility.score < 60 {
        3
    } else {
        2
    };
    let entrypoint_limit = if signals.entrypoint_clarity.score >= 70 {
        3
    } else {
        1
    };
    let key_config_limit = if signals.config_hygiene.score >= 70 {
        3
    } else {
        2
    };
    let overview_docs = map
        .docs
        .iter()
        .filter(|doc| doc.doc_type == "readme" || doc.doc_type == "architecture")
        .map(|doc| doc.path.clone())
        .take(3)
        .collect::<Vec<_>>();

    let mut area_candidates = map
        .areas
        .iter()
        .filter(|area| !area.inferred && !area.name.starts_with('.'))
        .map(|area| {
            let score = area_score(map, area.id.as_str(), area.name.as_str());
            let profile = area_profile(map, area.id.as_str());
            (score, profile, area.name.clone())
        })
        .filter(|(_, _, name)| {
            navigation_order.iter().any(|item| item == name)
                || overview_docs
                    .iter()
                    .any(|path| path.starts_with(&format!("{name}/")))
        })
        .collect::<Vec<_>>();
    area_candidates.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| right.1.code_bearing.cmp(&left.1.code_bearing))
            .then_with(|| left.2.cmp(&right.2))
    });
    let code_areas = select_top_areas(area_candidates.clone(), code_area_limit, true);
    let reference_areas = select_top_areas(area_candidates, reference_area_limit, false);

    let mut subarea_candidates = map
        .areas
        .iter()
        .filter(|area| area.inferred)
        .map(|area| {
            let score = subarea_score(map, area.id.as_str(), area.name.as_str());
            (score, area.name.clone())
        })
        .filter(|(_, name)| {
            code_areas
                .iter()
                .any(|area| name.starts_with(&format!("{area}/")) || name == area)
        })
        .collect::<Vec<_>>();
    subarea_candidates
        .sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    let subareas = subarea_candidates
        .into_iter()
        .take(4)
        .map(|(_, name)| name)
        .collect::<Vec<_>>();

    let mut entrypoints = map
        .edges
        .iter()
        .filter(|edge| matches!(edge.kind, EdgeKind::EntrypointFor))
        .filter_map(|edge| {
            let display = map.display_for(&edge.to);
            if display.ends_with(".py")
                || display.ends_with(".rs")
                || display.ends_with(".ts")
                || display.ends_with(".js")
                || display.ends_with(".gd")
            {
                Some((edge.confidence, display))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    entrypoints.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    let entrypoints =
        entrypoints
            .into_iter()
            .map(|(_, display)| display)
            .fold(Vec::new(), |mut acc, item| {
                if !acc.contains(&item) && acc.len() < entrypoint_limit {
                    acc.push(item);
                }
                acc
            });

    let mut key_configs = map
        .configs
        .iter()
        .filter(|config| config.value.is_none())
        .filter(|config| {
            if code_areas.is_empty() {
                return config_is_overview_eligible(
                    config.path.as_str(),
                    config.config_type.as_str(),
                );
            }
            config_is_overview_eligible(config.path.as_str(), config.config_type.as_str())
                && config
                    .area_id
                    .as_deref()
                    .map(|area_id| code_areas.iter().any(|area| area_id.ends_with(area)))
                    .unwrap_or(false)
        })
        .map(|config| {
            let score = config_score(
                map,
                config.id.as_str(),
                config.path.as_str(),
                config.config_type.as_str(),
            );
            (score, config.config_type.clone(), config.path.clone())
        })
        .collect::<Vec<_>>();
    key_configs.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.2.cmp(&right.2)));
    let mut key_config_paths = Vec::new();
    let mut seen_families = std::collections::BTreeSet::<String>::new();
    let mut seen_paths = std::collections::BTreeSet::<String>::new();
    for (_, config_type, path) in key_configs {
        let family = config_family_key(config_type.as_str(), path.as_str());
        if seen_families.contains(&family) || seen_paths.contains(&path) {
            continue;
        }
        seen_families.insert(family);
        seen_paths.insert(path.clone());
        key_config_paths.push(path);
        if key_config_paths.len() == key_config_limit {
            break;
        }
    }
    let key_configs = key_config_paths;

    let representative_code_files = navigation_order
        .iter()
        .filter(|item| is_code_like_path(item))
        .take(5)
        .cloned()
        .collect::<Vec<_>>();
    let representative_docs = navigation_order
        .iter()
        .filter(|item| is_doc_like_path(item))
        .take(5)
        .cloned()
        .collect::<Vec<_>>();

    RepoOverview {
        overview_docs,
        code_areas,
        reference_areas,
        subareas,
        entrypoints,
        key_configs,
        representative_code_files,
        representative_docs,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AreaProfile {
    code_bearing: bool,
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{build_repo_overview, repo_overview_seed};
    use crate::map::RepositoryMap;

    #[test]
    fn seed_deduplicates_without_sorting() {
        let paths = super::overview_seed(&[], &[], &[], ["z", "z", "a", "m", "a"]);
        assert_eq!(paths, ["z", "a", "m"]);
    }

    #[test]
    fn overview_key_configs_prefers_diverse_roles_over_duplicate_project_files() {
        let root = std::env::temp_dir().join("aethyme_engine_overview_config_diversity");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("godot")).expect("create godot dir");
        fs::create_dir_all(root.join("GameEngine/godot")).expect("create nested godot dir");
        fs::create_dir_all(root.join("GameEngine/rust/addgame/src")).expect("create rust dir");
        fs::write(root.join("README.md"), "# Demo\n").expect("write readme");
        fs::write(
            root.join("godot/project.godot"),
            "[application]\nrun/main_scene=\"res://main.tscn\"\n",
        )
        .expect("write root godot project");
        fs::write(
            root.join("GameEngine/godot/project.godot"),
            "[application]\nrun/main_scene=\"res://editor.tscn\"\n",
        )
        .expect("write nested godot project");
        fs::write(
            root.join("GameEngine/rust/addgame/Cargo.toml"),
            "[package]\nname=\"demo\"\n",
        )
        .expect("write cargo manifest");
        fs::write(
            root.join("GameEngine/rust/addgame/src/lib.rs"),
            "pub fn main() {}\n",
        )
        .expect("write rust source");

        let map = RepositoryMap::build(&root).expect("build repository map");
        let overview = build_repo_overview(&map, &repo_overview_seed(&map));

        assert!(
            overview
                .key_configs
                .contains(&"GameEngine/rust/addgame/Cargo.toml".to_string())
        );
        assert_eq!(
            overview
                .key_configs
                .iter()
                .filter(|path| path.ends_with("project.godot"))
                .count(),
            1
        );

        let _ = fs::remove_dir_all(&root);
    }
}
