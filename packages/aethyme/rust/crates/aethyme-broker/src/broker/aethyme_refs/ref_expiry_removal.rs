//! Judging refs in batches and deleting the expired ones.

use super::*;

impl crate::Broker {
    /// Judge `refs` from the cursor on and delete the doomed ones in batches.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn judge_and_delete_refs(
        &self,
        refs: &[RefEntry],
        archive_sessions: Option<&BTreeSet<i64>>,
        cursor: &mut Cursor,
        limits: Limits,
        now: i64,
        deadline: Instant,
        sessions: &mut Sessions<'_>,
        report: &mut AethymeRefsReport,
    ) {
        let _span = crate::phase_telemetry::span("ref_backlog_aethyme_judge");
        let root = self.main_root().to_path_buf();
        let start = cursor.refs_after.as_deref().map_or(0, |after| {
            refs.partition_point(|entry| entry.name.as_str() <= after)
        });
        let mut pending: Vec<&RefEntry> = Vec::new();
        // The ref judged just before the first pending one: where a stop
        // with refs still pending resumes.
        let mut before_pending: Option<String> = cursor.refs_after.clone();
        let mut last_judged: Option<String> = cursor.refs_after.clone();
        let mut stopped = false;
        let mut capped = false;
        let mut removed_this_pass = 0usize;
        let order = (start..refs.len()).chain(0..start);
        for index in order {
            if Instant::now() >= deadline {
                report.rule.skip("deadline");
                stopped = true;
                break;
            }
            if removed_this_pass + pending.len() >= limits.refs_per_pass {
                capped = true;
                break;
            }
            let entry = &refs[index];
            report.examine(entry.kind);
            let verdict = self.judge_ref(entry, archive_sessions, now, sessions);
            match verdict {
                Verdict::Keep(reason) => report.keep(entry.kind, reason),
                Verdict::Remove => {
                    if pending.is_empty() {
                        before_pending.clone_from(&last_judged);
                    }
                    pending.push(entry);
                }
            }
            last_judged = Some(entry.name.clone());
            if pending.len() >= limits.batch_refs {
                match self.flush_batch(&root, &mut pending, deadline, report) {
                    Ok(removed) => removed_this_pass += removed,
                    Err(why) => {
                        report.rule.skip(why);
                        stopped = true;
                        break;
                    }
                }
            }
        }
        if !pending.is_empty() && !stopped {
            match self.flush_batch(&root, &mut pending, deadline, report) {
                Ok(_) => {}
                Err(why) => {
                    report.rule.skip(why);
                    stopped = true;
                }
            }
        }
        if stopped && !pending.is_empty() {
            // Resume at the first ref that was not deleted.
            cursor.refs_after.clone_from(&before_pending);
            if cursor.refs_after.is_none() {
                cursor.refs_after = Some(String::new());
            }
        } else if stopped || capped {
            cursor.refs_after.clone_from(&last_judged);
        } else {
            cursor.refs_after = None;
        }
        // An empty cursor means "from the start" and is not unfinished work
        // unless the pass stopped.
        if cursor.refs_after.as_deref() == Some("") && !stopped {
            cursor.refs_after = None;
        }
    }

    /// Delete the pending refs as one gated batch. Returns how many went.
    fn flush_batch(
        &self,
        root: &Path,
        pending: &mut Vec<&RefEntry>,
        deadline: Instant,
        report: &mut AethymeRefsReport,
    ) -> Result<usize, &'static str> {
        if pending.is_empty() {
            return Ok(0);
        }
        let _pin = self.deletion_gate(deadline)?;
        let _span = crate::phase_telemetry::span("ref_backlog_aethyme_delete");
        let (removed, refused) = delete_refs(root, pending, deadline);
        report.batches += 1;
        let removed_names = removed.iter().map(String::as_str).collect::<BTreeSet<_>>();
        let mut per_kind: BTreeMap<Kind, u64> = BTreeMap::new();
        for entry in pending.iter() {
            if removed_names.contains(entry.name.as_str()) {
                *per_kind.entry(entry.kind).or_default() += 1;
            }
        }
        for (kind, count) in per_kind {
            report.removed(kind, count);
        }
        let mut refused_left = refused;
        for entry in pending.iter() {
            if refused_left == 0 {
                break;
            }
            if !removed_names.contains(entry.name.as_str()) {
                report.keep(entry.kind, "delete_refused");
                refused_left -= 1;
            }
        }
        let count = removed.len();
        pending.clear();
        Ok(count)
    }
}
