//! Pruning entry points and single-entry eviction.

use super::{CacheEntry, PruneReport, TemplateKeep, cache_entries, entries_in_use, repository_dir};
use crate::environments::lifecycle::Lifecycle;
use std::path::PathBuf;

impl Lifecycle {
    fn entries_in_use(&self) -> Result<Vec<PathBuf>, String> {
        entries_in_use(&self.store, &self.root)
    }

    pub fn cache_entries(&self) -> Vec<CacheEntry> {
        let in_use = self.entries_in_use().unwrap_or_default();
        cache_entries(&self.cache_root(), &in_use)
    }

    /// Evict unused cache entries through descriptor-bound inventory and
    /// deletion. Builds use the exact historical build lock; templates run
    /// `template_destroy` only after their marker and containing directory
    /// identities have been revalidated under the template lock.
    pub fn prune_cache(&mut self, all: bool) -> PruneReport {
        self.prune_cache_inner(all, None)
    }

    /// Evict a component's templates beyond the newest `keep` (#1237), by
    /// the same locks and use checks as `prune_cache`; a live environment's
    /// template is kept whatever its age. Builds are left alone.
    pub fn prune_templates_keeping(
        &mut self,
        repository: &str,
        component: &str,
        keep: usize,
    ) -> PruneReport {
        self.prune_cache_inner(
            false,
            Some(TemplateKeep {
                repository_dir: repository_dir(repository),
                component: component.to_string(),
                keep,
            }),
        )
    }
}
