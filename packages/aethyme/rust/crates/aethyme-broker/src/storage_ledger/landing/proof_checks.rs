//! Proving that a commit has landed.

use super::*;

impl LandingProver {
    /// `Ok` when every commit (full hexadecimal ids, already validated) is
    /// contained in `repository`'s default branch as it is now.
    pub fn prove(&mut self, repository: &Path, commits: &[String]) -> Result<(), Refusal> {
        let mut unique = Vec::new();
        let mut seen = BTreeSet::new();
        for commit in commits {
            if seen.insert(commit.as_str()) {
                unique.push(commit.clone());
            } else {
                self.stats.duplicate_commits += 1;
                crate::phase_telemetry::add("storage_landing_duplicate_commit", Duration::ZERO);
            }
        }
        let tip = self.current_tip(repository, false)?;
        self.prove_at(repository, &unique, &tip)?;
        // A removal follows an `Ok`: confirm the answer against the tip as
        // it is now, never a remembered one.
        self.stats.live_tip_checks += 1;
        crate::phase_telemetry::add("storage_landing_live_tip_check", Duration::ZERO);
        let live = self.read_tip(repository)?;
        if live == tip {
            return Ok(());
        }
        self.stats.live_tip_moved += 1;
        crate::phase_telemetry::add("storage_landing_live_tip_moved", Duration::ZERO);
        let tip = self.current_tip(repository, true)?;
        self.prove_at(repository, &unique, &tip)?;
        if self.read_tip(repository)? == tip {
            return Ok(());
        }
        Err(Refusal::Unproven(
            "the default branch kept moving while it was checked".into(),
        ))
    }

    /// Every commit against `tip`: what is known first (so one known
    /// unlanded commit costs no probe), then probes for the rest.
    fn prove_at(
        &mut self,
        repository: &Path,
        commits: &[String],
        tip: &str,
    ) -> Result<(), Refusal> {
        let facts = self
            .repositories
            .entry(repository.to_path_buf())
            .or_default();
        facts.asked.extend(commits.iter().cloned());
        if let Some(commit) = commits
            .iter()
            .find(|commit| facts.not_contained.contains(*commit))
        {
            self.stats.cached_not_contained += 1;
            crate::phase_telemetry::add("storage_landing_cached_not_contained", Duration::ZERO);
            return Err(Refusal::NotLanded(not_in(commit, tip)));
        }
        let unknown: Vec<String> = commits
            .iter()
            .filter(|commit| !facts.contained.contains(*commit))
            .cloned()
            .collect();
        let known = (commits.len() - unknown.len()) as u64;
        if known > 0 {
            self.stats.cached_contained += known;
            crate::phase_telemetry::add("storage_landing_cached_contained", Duration::ZERO);
        }
        for commit in &unknown {
            let probe_budget = self.probe_budget;
            let read = self.read(
                repository,
                &["merge-base", "--is-ancestor", commit, tip],
                probe_budget,
                Some("storage_landing_probe"),
            );
            if !matches!(read, Read::BudgetSpent) {
                self.stats.probes += 1;
            }
            let facts = self
                .repositories
                .entry(repository.to_path_buf())
                .or_default();
            match read {
                Read::Success(_) => {
                    self.stats.probe_contained += 1;
                    crate::phase_telemetry::add("storage_landing_probe_contained", Duration::ZERO);
                    facts.contained.insert(commit.clone());
                }
                Read::No => {
                    self.stats.probe_not_contained += 1;
                    crate::phase_telemetry::add(
                        "storage_landing_probe_not_contained",
                        Duration::ZERO,
                    );
                    facts.not_contained.insert(commit.clone());
                    return Err(Refusal::NotLanded(not_in(commit, tip)));
                }
                // A missing object or any other failure: not proven, and
                // not remembered either.
                Read::Failed => {
                    self.stats.probe_unproven += 1;
                    crate::phase_telemetry::add("storage_landing_probe_unproven", Duration::ZERO);
                    return Err(Refusal::Unproven(format!(
                        "commit {} could not be checked against {tip}",
                        short(commit)
                    )));
                }
                Read::TimedOut => {
                    self.stats.probe_timeouts += 1;
                    crate::phase_telemetry::add("storage_landing_probe_timeout", Duration::ZERO);
                    return Err(Refusal::Unproven(format!(
                        "commit {} was not proven landed within its time budget",
                        short(commit)
                    )));
                }
                Read::BudgetSpent => return Err(self.budget_spent()),
            }
        }
        Ok(())
    }

    /// The default tip, from the memo while it is younger than [`TIP_TTL`]
    /// (unless `fresh`); a moved tip carries forward what stays true.
    fn current_tip(&mut self, repository: &Path, fresh: bool) -> Result<String, Refusal> {
        if !fresh
            && let Some(facts) = self.repositories.get(repository)
            && !facts.tip.is_empty()
            && facts
                .resolved_at
                .is_some_and(|resolved| resolved.elapsed() < TIP_TTL)
        {
            self.stats.tip_memo_hits += 1;
            crate::phase_telemetry::add("storage_landing_tip_memo_hit", Duration::ZERO);
            return Ok(facts.tip.clone());
        }
        self.stats.tip_reads += 1;
        let tip = self.read_tip(repository)?;
        let mut facts = self.repositories.remove(repository).unwrap_or_default();
        if !facts.tip.is_empty() && facts.tip != tip {
            facts = self.advance(repository, facts, &tip);
        }
        facts.tip = tip.clone();
        facts.resolved_at = Some(Instant::now());
        if facts.contained.len() + facts.not_contained.len() > MAX_FACTS_PER_REPOSITORY {
            facts.contained.clear();
            facts.not_contained.clear();
        }
        self.repositories.insert(repository.to_path_buf(), facts);
        Ok(tip)
    }

    /// Carry facts from `facts.tip` to `tip`: only along a forward move,
    /// where the commits that landed meanwhile are exactly
    /// `rev-list <tip> ^<old tip>`. What was asked is kept either way.
    fn advance(&mut self, repository: &Path, facts: RepositoryFacts, tip: &str) -> RepositoryFacts {
        let _span = crate::phase_telemetry::span("storage_landing_tip_advance");
        let old = facts.tip.clone();
        let reset = |stats: &mut LandingStats, asked: BTreeSet<String>| {
            stats.tip_reset += 1;
            crate::phase_telemetry::add("storage_landing_tip_reset", Duration::ZERO);
            RepositoryFacts {
                asked,
                ..RepositoryFacts::default()
            }
        };
        let forward = self.read(
            repository,
            &["merge-base", "--is-ancestor", &old, tip],
            PROBE_BUDGET,
            None,
        );
        if !matches!(forward, Read::Success(_)) {
            return reset(&mut self.stats, facts.asked);
        }
        let mut facts = facts;
        if !facts.not_contained.is_empty() {
            let limit = format!("--max-count={}", MAX_ADVANCE_COMMITS + 1);
            let range = format!("^{old}");
            let Read::Success(listed) = self.read(
                repository,
                &["rev-list", &limit, tip, &range, "--"],
                PROBE_BUDGET,
                None,
            ) else {
                return reset(&mut self.stats, facts.asked);
            };
            let landed: BTreeSet<&str> = listed.lines().map(str::trim).collect();
            if landed.len() > MAX_ADVANCE_COMMITS {
                return reset(&mut self.stats, facts.asked);
            }
            let now_landed: Vec<String> = facts
                .not_contained
                .iter()
                .filter(|commit| landed.contains(commit.as_str()))
                .cloned()
                .collect();
            for commit in now_landed {
                facts.not_contained.remove(&commit);
                facts.contained.insert(commit);
            }
        }
        self.stats.tip_advanced += 1;
        crate::phase_telemetry::add("storage_landing_tip_advanced", Duration::ZERO);
        facts
    }
}
