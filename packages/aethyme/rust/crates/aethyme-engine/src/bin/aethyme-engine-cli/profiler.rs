//! Writing a map into the graph store.

use super::*;

impl StageProfiler {
    pub(super) fn new(command: &'static str, enabled: bool) -> Self {
        Self {
            command,
            enabled,
            stages: Vec::new(),
            started_at: std::time::Instant::now(),
        }
    }

    pub(super) fn stage<T, E, F>(&mut self, name: &'static str, f: F) -> Result<T, E>
    where
        F: FnOnce() -> Result<T, E>,
    {
        if !self.enabled {
            return f();
        }
        let start = std::time::Instant::now();
        let out = f();
        self.stages.push(StageEntry::Top {
            name: name.to_string(),
            ms: start.elapsed().as_millis(),
        });
        out
    }

    pub(super) fn stage_pure<T, F>(&mut self, name: &'static str, f: F) -> T
    where
        F: FnOnce() -> T,
    {
        if !self.enabled {
            return f();
        }
        let start = std::time::Instant::now();
        let out = f();
        self.stages.push(StageEntry::Top {
            name: name.to_string(),
            ms: start.elapsed().as_millis(),
        });
        out
    }

    /// Fold an existing `RepositoryBuildProfile`'s per-stage timings into the
    /// profiler output as substages of `parent`. Lets us see what's inside
    /// the otherwise-opaque map_build phase without re-instrumenting the
    /// build path.
    pub(super) fn attach_substages(
        &mut self,
        parent: &'static str,
        build_profile: &aethyme_engine::map::RepositoryBuildProfile,
    ) {
        if !self.enabled {
            return;
        }
        for stage in &build_profile.stages {
            self.stages.push(StageEntry::Sub {
                parent: parent.to_string(),
                name: stage.name.clone(),
                ms: stage.duration_ms,
            });
        }
    }
}
