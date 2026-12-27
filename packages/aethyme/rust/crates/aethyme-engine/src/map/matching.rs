//! Building the graph.

use super::*;

impl RepositoryMap {
    pub fn matching_target_ids(&self, target: &str) -> Vec<String> {
        let lowered = target.to_ascii_lowercase();
        let mut matches = Vec::new();

        if self.graph.nodes.iter().any(|node| node.id == target) {
            matches.push(target.to_string());
        }

        for area in &self.areas {
            if area.id == target
                || area.name.eq_ignore_ascii_case(&lowered)
                || area.path_prefix.eq_ignore_ascii_case(&lowered)
                || area.name.eq_ignore_ascii_case(target)
            {
                push_unique(&mut matches, area.id.clone());
            }
        }
        for directory in &self.directories {
            if directory.id == target
                || directory.path.eq_ignore_ascii_case(target)
                || directory.name.eq_ignore_ascii_case(target)
            {
                push_unique(&mut matches, directory.id.clone());
            }
        }
        for class in &self.classes {
            if class.id == target
                || class.name.eq_ignore_ascii_case(target)
                || class.qualified_name.eq_ignore_ascii_case(target)
            {
                push_unique(&mut matches, class.id.to_string());
            }
        }
        for function in &self.functions {
            if function.id == target
                || function.name.eq_ignore_ascii_case(target)
                || function.qualified_name.eq_ignore_ascii_case(target)
            {
                push_unique(&mut matches, function.id.to_string());
            }
        }
        for surface in &self.surfaces {
            if surface.id == target
                || surface.name.eq_ignore_ascii_case(target)
                || surface.detail.eq_ignore_ascii_case(target)
                || surface.display().eq_ignore_ascii_case(target)
            {
                push_unique(&mut matches, surface.id.to_string());
            }
        }
        for doc in &self.docs {
            if doc.id == target
                || doc.path.eq_ignore_ascii_case(target)
                || doc.title.eq_ignore_ascii_case(target)
            {
                push_unique(&mut matches, doc.id.clone());
            }
        }
        for config in &self.configs {
            if config.id == target || config.path.eq_ignore_ascii_case(target) {
                push_unique(&mut matches, config.id.clone());
            }
        }
        for unresolved in &self.unresolved {
            if unresolved.id.as_str() == target || unresolved.name.eq_ignore_ascii_case(target) {
                push_unique(&mut matches, unresolved.id.to_string());
            }
        }
        for file in &self.files {
            if file.id == target
                || file.path.eq_ignore_ascii_case(target)
                || file.name.eq_ignore_ascii_case(target)
            {
                push_unique(&mut matches, file.id.clone());
            }
        }

        if matches.is_empty() {
            matches.push(target.to_string());
        }
        matches
    }
}
