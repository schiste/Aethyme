//! The integration state of owned commits.

use super::*;

impl Broker {
    /// The integration state a plan against `base` gives each of `commits`,
    /// in order. Every commit must be one `base` does not reach.
    pub(super) fn states_outside(
        &self,
        commits: &[String],
        base: &str,
        baseline: &str,
        hashed: &mut usize,
    ) -> Result<Vec<(String, SubmissionIntegrationState)>, BrokerOpError> {
        if commits.is_empty() {
            return Ok(Vec::new());
        }
        let repo = self.repo_handle();
        let shapes = repo.commit_shapes(commits)?;
        let outside = commits.iter().collect::<BTreeSet<_>>();
        let second_parents = shapes
            .values()
            .filter(|shape| shape.parents.len() == 2 && !outside.contains(&shape.parents[1]))
            .map(|shape| shape.parents[1].clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let second_parent_shapes = repo.commit_shapes(&second_parents)?;
        let exact_sync = |commit: &String| {
            let shape = &shapes[commit];
            shape.parents.len() == 2
                && second_parent_shapes
                    .get(&shape.parents[1])
                    .is_some_and(|second| second.tree == shape.tree)
                && repo.is_ancestor(&shape.parents[1], base)
        };
        let synced = commits
            .iter()
            .filter(|commit| exact_sync(commit))
            .collect::<BTreeSet<_>>();
        let compared = commits
            .iter()
            .filter(|commit| !synced.contains(commit) && !shapes[*commit].parents.is_empty())
            .map(|commit| (commit.clone(), true))
            .collect::<Vec<_>>();
        let matches = self.patch_match_counts(&compared, base, baseline, hashed)?;
        Ok(commits
            .iter()
            .map(|commit| {
                let state = if synced.contains(commit) {
                    SubmissionIntegrationState::AlreadyIntegratedByAncestry
                } else {
                    match matches.get(commit).copied().unwrap_or(0) {
                        0 => SubmissionIntegrationState::Pending,
                        1 => SubmissionIntegrationState::AlreadyIntegratedByStablePatchIdentity,
                        _ => SubmissionIntegrationState::Ambiguous,
                    }
                };
                (commit.clone(), state)
            })
            .collect())
    }

    /// How many of `base`'s first-parent commits beyond `baseline` carry the
    /// same patch as each of `compared`; a commit without one is absent.
    fn patch_match_counts(
        &self,
        compared: &[(String, bool)],
        base: &str,
        baseline: &str,
        hashed: &mut usize,
    ) -> Result<BTreeMap<String, usize>, BrokerOpError> {
        if compared.is_empty() {
            return Ok(BTreeMap::new());
        }
        let repo = self.repo_handle();
        let (candidates, comparable) = {
            let _span = crate::phase_telemetry::span("adopt_ownership_candidates");
            let candidates = repo.first_parent_commits_excluding_oldest(base, baseline)?;
            let shapes = repo.commit_shapes(&candidates)?;
            let candidates = candidates
                .into_iter()
                .map(|commit| {
                    let has_parent = !shapes[&commit].parents.is_empty();
                    (commit, has_parent)
                })
                .collect::<Vec<_>>();
            let comparable = repo.commits_sharing_changed_paths(
                compared,
                &candidates,
                &mut PatchIdCache::default(),
            )?;
            (candidates, comparable)
        };
        *hashed += comparable.len();
        let patch_ids = repo.first_parent_patch_ids(&comparable)?;
        let mut by_patch = BTreeMap::<&str, usize>::new();
        for (candidate, _) in &candidates {
            if let Some(patch) = patch_ids.get(candidate) {
                *by_patch.entry(patch).or_default() += 1;
            }
        }
        Ok(compared
            .iter()
            .filter_map(|(commit, _)| {
                let count = by_patch.get(patch_ids.get(commit)?.as_str())?;
                Some((commit.clone(), *count))
            })
            .collect())
    }
}
