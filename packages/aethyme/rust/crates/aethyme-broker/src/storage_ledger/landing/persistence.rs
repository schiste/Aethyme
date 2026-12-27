//! Loading and saving the cached facts.

use super::*;

impl LandingProver {
    /// Merge the persisted "not contained" facts into this prover.
    pub fn load(&mut self, host_state: &Path) {
        let _span = crate::phase_telemetry::span("storage_landing_cache_load");
        let Ok(bytes) = std::fs::read(host_state.join(CACHE_FILE)) else {
            return;
        };
        let Ok(file) = serde_json::from_slice::<CacheFile>(&bytes) else {
            return;
        };
        if file.schema != CACHE_SCHEMA {
            return;
        }
        for cached in file.repositories {
            if !is_full_commit_id(&cached.tip)
                || cached.not_contained.len() > MAX_FACTS_PER_REPOSITORY
                || !cached
                    .not_contained
                    .iter()
                    .all(|commit| is_full_commit_id(commit))
            {
                continue;
            }
            self.repositories
                .entry(cached.repository)
                .or_insert(RepositoryFacts {
                    tip: cached.tip,
                    not_contained: cached.not_contained,
                    ..RepositoryFacts::default()
                });
        }
    }

    /// Persist the "not contained" facts this process asked about (a
    /// removed archive's commits, and a repository nobody asks about any
    /// more, drop out).
    pub fn save(&self, host_state: &Path) -> std::io::Result<()> {
        let _span = crate::phase_telemetry::span("storage_landing_cache_save");
        let repositories: Vec<CachedRepository> = self
            .repositories
            .iter()
            .filter(|(_, facts)| !facts.asked.is_empty() && is_full_commit_id(&facts.tip))
            .map(|(repository, facts)| CachedRepository {
                repository: repository.clone(),
                tip: facts.tip.clone(),
                not_contained: facts
                    .not_contained
                    .intersection(&facts.asked)
                    .cloned()
                    .collect(),
            })
            .collect();
        let path = host_state.join(CACHE_FILE);
        if repositories.is_empty() && !path.exists() {
            return Ok(());
        }
        let file = CacheFile {
            schema: CACHE_SCHEMA,
            repositories,
        };
        let bytes = serde_json::to_vec(&file).map_err(std::io::Error::other)?;
        super::super::write_atomically(&path, &bytes)
    }
}
