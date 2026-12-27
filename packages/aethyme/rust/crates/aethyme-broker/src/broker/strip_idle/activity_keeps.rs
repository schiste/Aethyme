//! Keeping a checkout for activity and tallying what was kept.

use super::*;

impl Broker {
    /// Keep a checkout for recent file activity of kind `evidence`, and queue
    /// it for byte measurement at the end of the pass.
    pub(super) fn keep_for_activity(
        &self,
        report: &mut IdleStripReport,
        session_id: i64,
        worktree: &Path,
        declared_outputs: &[String],
        evidence: &'static str,
    ) -> IdleStrip {
        report.kept_recent_files += 1;
        crate::phase_telemetry::add("checkout_idle_strip_kept_recent_files", Duration::ZERO);
        crate::phase_telemetry::attach(
            "checkout_idle_strip_recent_file_evidence",
            serde_json::json!({ "session_id": session_id, "evidence": evidence }),
        );
        if report.pending_kept.len() < IDLE_STRIP_KEPT_SAMPLES_PER_PASS {
            report.pending_kept.push(PendingKeptSample {
                session_id,
                worktree: worktree.to_path_buf(),
                declared_outputs: declared_outputs.to_vec(),
            });
        }
        IdleStrip::Refused("recent_file_activity")
    }

    /// Measure what the checkouts kept for recent file activity hold in the
    /// directories the strip would cover, for the byte estimate. Run after
    /// every stripped checkout was measured, so it only uses what is left of
    /// the pass's measurement budget.
    pub(super) fn sample_kept_checkouts(&self, report: &mut IdleStripReport, deadline: Instant) {
        let pending = std::mem::take(&mut report.pending_kept);
        for kept in pending {
            if Instant::now() >= deadline
                || Duration::from_millis(report.measure_ms) >= IDLE_STRIP_MEASURE_PASS_BUDGET
            {
                break;
            }
            let _span = crate::phase_telemetry::span("checkout_idle_strip_kept_sample");
            let checkout_deadline = deadline.min(Instant::now() + IDLE_STRIP_CHECKOUT_BUDGET);
            let discovered =
                super::super::strip::regenerable_candidates(&kept.worktree, checkout_deadline);
            super::super::strip::note_discovery_outcome(
                super::super::strip::DiscoveryLane::IdleKeptSample,
                &discovered,
            );
            let Ok(candidates) = discovered else {
                continue;
            };
            let covered: Vec<_> = candidates
                .into_iter()
                .filter(|candidate| idle_coverage(&kept.declared_outputs, candidate).is_some())
                .collect();
            let sizes = self.measure_covered(report, &kept.worktree, &covered, checkout_deadline);
            if sizes.len() == covered.len() {
                let bytes = sizes
                    .values()
                    .fold(0_u64, |sum, bytes| sum.saturating_add(*bytes));
                report.samples.insert(kept.session_id, bytes);
                report.kept_sampled += 1;
                crate::phase_telemetry::add("checkout_idle_strip_kept_sampled", Duration::ZERO);
            }
        }
    }

    /// Bytes of `covered` candidates, within this checkout's budget and what
    /// is left of the pass budget; unmeasured ones are left out.
    pub(super) fn measure_covered(
        &self,
        report: &mut IdleStripReport,
        worktree: &Path,
        covered: &[super::super::strip::StripCandidate],
        deadline: Instant,
    ) -> BTreeMap<String, u64> {
        let _span = crate::phase_telemetry::span("checkout_idle_strip_measure");
        let started = Instant::now();
        let pass_left =
            IDLE_STRIP_MEASURE_PASS_BUDGET.saturating_sub(Duration::from_millis(report.measure_ms));
        let measure_deadline = deadline.min(started + IDLE_STRIP_MEASURE_BUDGET.min(pass_left));
        let sizes = covered
            .iter()
            .filter_map(|candidate| {
                if Instant::now() >= measure_deadline {
                    return None;
                }
                crate::disk_headroom::directory_usage_bounded(
                    &worktree.join(&candidate.relative),
                    measure_deadline,
                )
                .map(|usage| (candidate.relative.clone(), usage.bytes))
            })
            .collect();
        report.measure_ms = report
            .measure_ms
            .saturating_add(super::super::strip::elapsed_ms(started));
        sizes
    }
}

/// Add one checkout's removed and kept directories, by kind, to `report`.
pub(super) fn tally_kinds(
    report: &mut IdleStripReport,
    candidates: &[super::super::strip::StripCandidate],
    stripped: &[String],
    sizes: &BTreeMap<String, u64>,
) {
    for candidate in candidates {
        let label = kind_label(candidate);
        let tally = report.by_kind.entry(label).or_default();
        let bytes = sizes.get(&candidate.relative).copied();
        if bytes.is_none() {
            tally.unmeasured += 1;
        }
        if stripped.contains(&candidate.relative) {
            tally.removed += 1;
            match bytes {
                Some(bytes) => tally.removed_bytes = tally.removed_bytes.saturating_add(bytes),
                None => {
                    tally.removed_unmeasured += 1;
                    crate::phase_telemetry::add(
                        "checkout_idle_strip_removed_unmeasured",
                        Duration::ZERO,
                    );
                }
            }
            crate::phase_telemetry::add(removed_counter(label), Duration::ZERO);
        } else {
            tally.kept += 1;
            tally.kept_bytes = tally.kept_bytes.saturating_add(bytes.unwrap_or(0));
            crate::phase_telemetry::add(kept_counter(label), Duration::ZERO);
        }
    }
}
