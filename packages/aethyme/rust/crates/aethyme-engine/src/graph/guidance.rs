use crate::graph::anchors::file_for_symbol;
use std::collections::BTreeSet;

use crate::context_pack::{Anchor, AnchorKind};
use crate::map::RepositoryMap;
use crate::model::risk::RiskLevel;
use crate::model::scope::{ScopeBoundary, ScopeItem, ScopeKind};
use crate::model::task::TaskKind;

mod areas;
mod out_of_scope;
use areas::{area_name, file_in_primary_areas, primary_area_names};
pub use out_of_scope::{build_out_of_scope, build_out_of_scope_activated};

pub fn build_in_scope(map: &RepositoryMap, anchors: &[Anchor], max_files: usize) -> ScopeBoundary {
    let mut boundary = ScopeBoundary::default();
    let mut files: Vec<String> = Vec::new();
    let primary_areas = primary_area_names(map, anchors);
    let primary_area_set: BTreeSet<String> = primary_areas.iter().cloned().collect();

    for anchor in anchors {
        match anchor.kind {
            AnchorKind::File | AnchorKind::Symbol => {
                if let Some(file) = anchor
                    .file
                    .as_deref()
                    .or_else(|| file_for_symbol(map, &anchor.id))
                {
                    if !primary_area_set.is_empty()
                        && !file_in_primary_areas(map, file, &primary_area_set)
                    {
                        continue;
                    }
                    if !files.iter().any(|f| f == file) {
                        files.push(file.to_string());
                    }
                }
            }
            AnchorKind::Folder => {
                let area_name = map
                    .areas
                    .iter()
                    .find(|area| area.id == anchor.id || area.name == anchor.id)
                    .map(|area| area.name.clone())
                    .unwrap_or_else(|| anchor.id.clone());
                push_unique_area(&mut boundary, area_name, "primary top-level area");
            }
        }
    }

    for area in &primary_areas {
        push_unique_area(&mut boundary, area.clone(), "primary top-level area");
    }

    for file in files.into_iter().take(max_files) {
        boundary.files.push(ScopeItem::new(
            file.clone(),
            ScopeKind::File,
            "anchor-adjacent file",
        ));
        for function in map
            .functions
            .iter()
            .filter(|function| function.file_path == file)
        {
            if !primary_area_set.is_empty()
                && !function
                    .area_id
                    .as_deref()
                    .and_then(|area_id| area_name(map, area_id))
                    .is_some_and(|area| primary_area_set.contains(&area))
            {
                continue;
            }
            boundary.symbols.push(ScopeItem::new(
                format!("{}::{}", function.file_path, function.name),
                ScopeKind::Symbol,
                "function defined in in-scope file",
            ));
        }
        for class in map.classes.iter().filter(|class| class.file_path == file) {
            if !primary_area_set.is_empty()
                && !class
                    .area_id
                    .as_deref()
                    .and_then(|area_id| area_name(map, area_id))
                    .is_some_and(|area| primary_area_set.contains(&area))
            {
                continue;
            }
            boundary.symbols.push(ScopeItem::new(
                format!("{}::{}", class.file_path, class.name),
                ScopeKind::Symbol,
                "class defined in in-scope file",
            ));
        }
    }

    boundary.sort();
    boundary
}

pub fn navigation_order(anchors: &[Anchor]) -> Vec<String> {
    let mut order = Vec::new();
    for anchor in anchors {
        let value = anchor.file.clone().unwrap_or_else(|| anchor.id.clone());
        if !order.contains(&value) {
            order.push(value);
        }
    }
    order
}

fn push_unique_area(boundary: &mut ScopeBoundary, value: String, reason: &str) {
    let item = ScopeItem::new(value, ScopeKind::Area, reason);
    if !boundary.areas.contains(&item) {
        boundary.areas.push(item);
    }
}
