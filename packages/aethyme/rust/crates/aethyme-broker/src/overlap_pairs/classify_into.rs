//! Classifying pairs into the cache.

use super::*;

impl Broker {
    /// Bring `cache`'s verdict for each pair of `grouped` up to date, within
    /// `budget`. Returns the pairs in the order they were judged.
    pub(super) fn classify_into(
        &self,
        grouped: &BTreeMap<PairKey, Vec<String>>,
        budget: std::time::Duration,
        cache: &mut BTreeMap<String, CachedPair>,
    ) -> Result<Vec<PairKey>, BrokerOpError> {
        let _span = crate::phase_telemetry::span("overlap_classification");
        let sessions: BTreeMap<i64, String> = self
            .store_ref()
            .live_sessions()?
            .into_iter()
            .map(|session| (session.id, session.worktree_path))
            .collect();
        // Every path each session overlaps on, across all its pairs. A
        // session's state is read once per pass over this union, not once
        // per pair: with N sessions sharing a file there are N*(N-1)/2 pairs,
        // and reading state runs several Git commands in the worktree.
        let mut session_paths: BTreeMap<i64, BTreeSet<String>> = BTreeMap::new();
        for ((a, b), paths) in grouped {
            for session in [a, b] {
                session_paths
                    .entry(*session)
                    .or_default()
                    .extend(paths.iter().cloned());
            }
        }
        let read_state = |session: i64| -> Result<SessionState, StateError> {
            let _span = crate::phase_telemetry::span("overlap_state_read");
            let worktree = sessions
                .get(&session)
                .ok_or_else(|| StateError::Other(format!("session {session} is not live")))?;
            let checkout = GitRepo::discover(Path::new(worktree))
                .map_err(|error| StateError::Other(format!("session {session}: {error}")))?;
            // An index with unmerged entries cannot become a tree, and a
            // half-finished merge or rebase is not the session's work yet.
            if let Some(operation) = checkout
                .operation_in_progress()
                .map_err(|error| StateError::Other(format!("session {session}: {error}")))?
            {
                return Err(StateError::MidOperation(operation.describe(session)));
            }
            let paths: Vec<String> = session_paths
                .get(&session)
                .map(|paths| paths.iter().cloned().collect())
                .unwrap_or_default();
            session_state(&checkout, &paths).map_err(StateError::Other)
        };
        let mut states: BTreeMap<i64, Result<SessionState, StateError>> = BTreeMap::new();

        // Pairs never classified go first, so a pass the budget cuts short
        // still makes progress on what nobody has seen yet.
        let mut order: Vec<(&PairKey, &Vec<String>)> = grouped.iter().collect();
        order.sort_by_key(|(key, _)| {
            cache
                .get(&pair_key_string(**key))
                .is_some_and(|entry| entry.classified)
        });

        let started = std::time::Instant::now();
        // Reading a session's state runs several Git commands in its
        // worktree and the sessions share nothing, so the states the pairs
        // below will ask for are read side by side, a batch at a time so the
        // budget is still checked between batches. One after another they
        // were most of a 10 s classification over 102 sessions (2026-11-11).
        let mut wanted: Vec<i64> = Vec::new();
        for (key, _) in &order {
            for session in [key.0, key.1] {
                if !wanted.contains(&session) {
                    wanted.push(session);
                }
            }
        }
        for batch in wanted.chunks(STATE_READ_BATCH) {
            if started.elapsed() >= budget {
                break;
            }
            let read = crate::worktree_report::inspect_in_parallel(batch, |session| {
                STATE_READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                read_state(*session)
            });
            states.extend(batch.iter().copied().zip(read));
        }
        let mut judged = Vec::new();
        for (key, paths) in order {
            let entry = cache.entry(pair_key_string(*key)).or_default();
            if started.elapsed() >= budget {
                // Keep a previous verdict untouched; its input key no longer
                // matching makes the next pass recheck it.
                if !entry.classified {
                    entry.severity = Some(OverlapSeverity::Low);
                    entry.conflicting_paths.clear();
                    entry.reason = BUDGET_EXHAUSTED_REASON.into();
                    entry.input_key.clear();
                }
            } else {
                for session in [key.0, key.1] {
                    states.entry(session).or_insert_with(|| {
                        STATE_READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        read_state(session)
                    });
                }
                let left = &states[&key.0];
                let right = &states[&key.1];
                match (left, right) {
                    (Ok(left), Ok(right)) => {
                        let current = input_key(left, right, paths);
                        if !entry.classified || entry.input_key != current {
                            let _span = crate::phase_telemetry::span("overlap_pair_merge");
                            match classify(self.repo_handle(), left, right, paths) {
                                Ok(conflicting) => {
                                    entry.severity = Some(if conflicting.is_empty() {
                                        OverlapSeverity::Low
                                    } else {
                                        OverlapSeverity::High
                                    });
                                    entry.reason = if conflicting.is_empty() {
                                        "the overlapping edits merge cleanly".into()
                                    } else {
                                        format!(
                                            "Git reports a conflict on {} path(s)",
                                            conflicting.len()
                                        )
                                    };
                                    entry.conflicting_paths = conflicting;
                                    entry.classified = true;
                                }
                                Err(error) => {
                                    entry.severity = Some(OverlapSeverity::Low);
                                    entry.conflicting_paths.clear();
                                    entry.classified = false;
                                    entry.reason = format!("could not classify: {error}");
                                }
                            }
                            entry.input_key = current;
                        }
                    }
                    (Err(error), _) | (_, Err(error)) => {
                        entry.severity = Some(OverlapSeverity::Low);
                        entry.conflicting_paths.clear();
                        entry.classified = false;
                        entry.reason = match error {
                            StateError::MidOperation(reason) => reason.clone(),
                            StateError::Other(error) => format!("could not classify: {error}"),
                        };
                        entry.input_key.clear();
                    }
                }
            }
            judged.push(*key);
        }
        Ok(judged)
    }

    /// The classified pair for two sessions, if they currently overlap.
    pub(crate) fn overlap_pair_between(
        &self,
        overlaps: &[Overlap],
        first: i64,
        second: i64,
    ) -> Option<OverlapPair> {
        let key = (first.min(second), first.max(second));
        self.overlap_pairs_snapshot(overlaps)
            .into_iter()
            .find(|pair| (pair.session_a, pair.session_b) == key)
    }
}
