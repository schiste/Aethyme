//! Archiving the transcripts a pass found eligible.

use super::*;

impl Pass<'_> {
    pub(super) fn archive_eligible<P: OpenFileProbe>(
        &self,
        mut remaining: Vec<Transcript>,
        probes: &mut Probes<'_, P>,
        hooks: &mut dyn Hooks,
        report: &mut RunReport,
    ) {
        let started = Instant::now();
        let mut pacer = Pacer::new(Some(self.config.effective_bytes_per_second()));
        let mut compress = Duration::ZERO;
        let mut verify = Duration::ZERO;
        // Published copies whose originals are still in place; removed in
        // batches (see `flush_removals`), and always before this returns.
        let mut pending: Vec<archive::Published> = Vec::new();
        let mut pending_transcripts: Vec<Transcript> = Vec::new();
        let mut batch_started = Instant::now();
        while !remaining.is_empty() {
            if pending.len() >= REMOVAL_BATCH_FILES
                || (!pending.is_empty() && batch_started.elapsed() >= REMOVAL_BATCH_AGE)
            {
                self.flush_removals(&mut pending, &mut pending_transcripts, probes, report);
            }
            if self
                .options
                .budget
                .is_some_and(|budget| started.elapsed() >= budget)
            {
                report.budget_exhausted = true;
                break;
            }
            // The largest transcript whose compressed copy fits next to it:
            // the original only goes after the copy exists, so the lane must
            // never need space it does not have.
            let chosen = remaining
                .iter()
                .enumerate()
                .find_map(|(position, transcript)| {
                    let available = self.available_for(transcript)?;
                    pacing::fits(available, transcript.bytes).then_some((position, available))
                });
            let Some((position, available)) = chosen else {
                if !pending.is_empty() {
                    // Removing the batch's originals frees their space.
                    self.flush_removals(&mut pending, &mut pending_transcripts, probes, report);
                    continue;
                }
                report.insufficient_space = true;
                for _ in 0..remaining.len() {
                    report.count_skip(SkipReason::InsufficientSpace);
                }
                report.warnings.push(
                    "insufficient_space: no remaining eligible transcript fits in the free space of its archive volume (it needs a third of its size plus 256 MiB); free space elsewhere, then run again"
                        .into(),
                );
                break;
            };
            let transcript = remaining.remove(position);
            if self.layout.open_root(transcript.provider).is_none() {
                continue;
            }
            let Some((source, destination)) = self.roots.for_transcript(&transcript) else {
                report.skip(
                    &transcript,
                    SkipReason::UnsafePath,
                    "provider root failed validation",
                );
                continue;
            };
            if !self
                .index
                .conflict_due(&transcript.path, self.now_ms)
                .unwrap_or(true)
            {
                report.skip(&transcript, SkipReason::DestinationConflictBackoff, "");
                continue;
            }
            if transcript.provider == Provider::Claude {
                // Fresh: a session may have started since the pass judged it.
                let processes = probes.agents.claude_processes();
                if let Err(reason) = claude_check(&processes, &transcript) {
                    report.skip(&transcript, reason, "");
                    continue;
                }
            }
            let confinement = archive::Confinement {
                source,
                destination,
            };
            pacer.set_rate(pacing::choose_rate(
                self.config.effective_bytes_per_second(),
                Some(available),
                self.config.free_space_floor_bytes,
            ));
            let mut context = ArchiveContext {
                index: self.index,
                open_files: &mut *probes.open_files,
                pacer: &mut pacer,
                hooks: &mut *hooks,
                now_ms: self.now_ms,
            };
            match archive::archive_one(&mut context, &transcript, &confinement) {
                Ok(published) => {
                    super::super::best_effort(self.index.clear_conflict(&transcript.path));
                    compress += published.archived.compress_time;
                    verify += published.archived.verify_time;
                    if pending.is_empty() {
                        batch_started = Instant::now();
                    }
                    pending.push(published);
                    pending_transcripts.push(transcript);
                }
                Err(skipped) => {
                    if skipped.reason == SkipReason::DestinationConflict {
                        // Recorded once, then retried with a growing backoff.
                        super::super::best_effort(
                            self.index.record_conflict(&transcript.path, self.now_ms),
                        );
                    }
                    report.skip(&transcript, skipped.reason, &skipped.detail);
                }
            }
        }
        // Every exit from the loop (done, budget, no space) lands here.
        self.flush_removals(&mut pending, &mut pending_transcripts, probes, report);
        report.paced_bytes_per_second = pacer.rate();
        report.pacing_slept_ms = pacer.slept().as_millis() as u64;
        report.phase("transcripts_compress", compress);
        report.phase("transcripts_verify", verify);
        report.phase("transcripts_archive", started.elapsed());
    }
}
