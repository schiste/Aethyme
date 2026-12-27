//! Which groups a path is in and may reach.

use super::*;

impl BoundaryPolicy {
    /// The groups a path counts toward, sorted. Empty for a shared path and
    /// for a path in no group.
    pub fn groups_for(&self, path: &str) -> Vec<&str> {
        if self
            .shared
            .iter()
            .any(|pattern| crate::review_trigger::path_matches(pattern, path))
        {
            return Vec::new();
        }
        self.groups
            .iter()
            .filter(|(_, patterns)| {
                patterns
                    .iter()
                    .any(|pattern| crate::review_trigger::path_matches(pattern, path))
            })
            .map(|(name, _)| name.as_str())
            .collect()
    }

    /// Whether these groups may travel in one pull request.
    pub fn allows(&self, touched: &BTreeSet<String>) -> bool {
        touched.len() <= 1 || self.allowed_by(touched).is_some()
    }

    /// The `allow` set that covers every touched group, when one does.
    pub fn allowed_by(&self, touched: &BTreeSet<String>) -> Option<Vec<String>> {
        self.allow
            .iter()
            .find(|set| touched.iter().all(|group| set.contains(group)))
            .cloned()
    }
}
