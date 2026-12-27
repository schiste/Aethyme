//! Building the graph.

use super::*;

impl MapIndex {
    pub(super) fn build(map: &RepositoryMap) -> Self {
        let capacity = map.files.len()
            + map.functions.len()
            + map.classes.len()
            + map.surfaces.len()
            + map.docs.len()
            + map.configs.len()
            + map.unresolved.len()
            + map.areas.len();
        let mut area_id_by_id = HashMap::with_capacity(capacity);
        let mut display_by_id = HashMap::with_capacity(capacity);

        for file in &map.files {
            area_id_by_id.insert(file.id.clone(), file.area_id.clone());
            display_by_id.insert(file.id.clone(), file.path.clone());
        }
        for function in &map.functions {
            area_id_by_id.insert(
                function.id.to_string(),
                function.area_id.as_deref().map(String::from),
            );
            display_by_id.insert(
                function.id.to_string(),
                format!("{}::{}", function.file_path, function.name),
            );
        }
        for class in &map.classes {
            area_id_by_id.insert(
                class.id.to_string(),
                class.area_id.as_deref().map(String::from),
            );
            display_by_id.insert(
                class.id.to_string(),
                format!("{}::{}", class.file_path, class.name),
            );
        }
        for surface in &map.surfaces {
            area_id_by_id.insert(
                surface.id.to_string(),
                surface.area_id.as_deref().map(String::from),
            );
            display_by_id.insert(surface.id.to_string(), surface.display());
        }
        for doc in &map.docs {
            area_id_by_id.insert(doc.id.clone(), doc.area_id.clone());
            display_by_id.insert(doc.id.clone(), doc.path.clone());
        }
        for config in &map.configs {
            area_id_by_id.insert(config.id.clone(), config.area_id.clone());
            display_by_id.insert(config.id.clone(), config.path.clone());
        }
        for unresolved in &map.unresolved {
            area_id_by_id.insert(
                unresolved.id.to_string(),
                unresolved.area_id.as_deref().map(String::from),
            );
            display_by_id.insert(
                unresolved.id.to_string(),
                format!("{}::{}", unresolved.file_path, unresolved.name),
            );
        }
        for area in &map.areas {
            area_id_by_id.insert(area.id.clone(), Some(area.id.clone()));
            display_by_id.insert(area.id.clone(), area.name.clone());
        }

        // Build the inverted edge index: edge.to → indices into map.edges
        let mut edges_in_by_target_id: HashMap<String, Vec<usize>> = HashMap::new();
        for (idx, edge) in map.edges.iter().enumerate() {
            edges_in_by_target_id
                .entry(edge.to.to_string())
                .or_default()
                .push(idx);
        }

        Self {
            area_id_by_id,
            display_by_id,
            edges_in_by_target_id,
        }
    }
}
