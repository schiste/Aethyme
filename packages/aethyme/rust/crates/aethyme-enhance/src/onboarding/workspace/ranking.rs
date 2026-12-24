//! Ranking and looking up workspaces.

use super::*;

impl WorkspaceInventory {
    pub(in crate::onboarding) fn ranked(&self) -> Vec<&WorkspaceDescriptor> {
        let mut ranked = self.workspaces.iter().collect::<Vec<_>>();
        ranked.sort_by(|left, right| {
            let left_root = left.root == ".";
            let right_root = right.root == ".";
            right_root
                .cmp(&left_root)
                .then(right.declares_workspace.cmp(&left.declares_workspace))
                .then(right.members.len().cmp(&left.members.len()))
                .then(right.ci_mention_count.cmp(&left.ci_mention_count))
                .then(
                    right
                        .executable_entrypoint_count
                        .cmp(&left.executable_entrypoint_count),
                )
                .then(right.source_file_count.cmp(&left.source_file_count))
                .then(left.root.cmp(&right.root))
                .then(left.manifest_kind.cmp(&right.manifest_kind))
        });
        ranked
    }

    pub(in crate::onboarding) fn primary(&self) -> Option<&WorkspaceDescriptor> {
        self.ranked().into_iter().next()
    }

    pub(in crate::onboarding) fn languages_primary_first(&self) -> Vec<String> {
        let mut languages = Vec::new();
        let mut seen = BTreeSet::new();
        for workspace in self.ranked() {
            for language in &workspace.languages {
                if seen.insert(language.clone()) {
                    languages.push(language.clone());
                }
            }
        }
        languages
    }

    pub(in crate::onboarding) fn workspace_for_path(
        &self,
        path: &str,
    ) -> Option<&WorkspaceDescriptor> {
        self.workspaces
            .iter()
            .filter(|workspace| is_within_root(path, &workspace.root))
            .max_by(|left, right| {
                path_depth(&left.root)
                    .cmp(&path_depth(&right.root))
                    .then_with(|| right.root.cmp(&left.root))
            })
    }
}
