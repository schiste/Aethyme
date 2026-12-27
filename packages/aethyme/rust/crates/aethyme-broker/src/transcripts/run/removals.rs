//! Removing published originals in batches.

use super::*;

impl Pass<'_> {
    /// Free bytes on the volume an archive of `transcript` would go to.
    pub(super) fn available_for(&self, transcript: &Transcript) -> Option<u64> {
        if let Some(bytes) = self.environment.free_space_override {
            return Some(bytes);
        }
        crate::disk_headroom::available_headroom_at_or_above(&transcript.destination)
            .map(|headroom| headroom.bytes)
    }

    /// Remove the originals of a batch of published copies, judged against
    /// one host-wide open-file observation taken now, after the batch's last
    /// copy was verified. A source that is open in it, or changed since it
    /// was compressed, keeps its place and its copy is discarded. An
    /// incomplete observation removes nothing and discards every copy of
    /// the batch: the pass's state is then exactly as before it compressed
    /// them (no index row for an archive whose original is still there), at
    /// the cost of compressing them again on a later pass.
    pub(super) fn flush_removals<P: OpenFileProbe>(
        &self,
        pending: &mut Vec<archive::Published>,
        transcripts: &mut Vec<Transcript>,
        probes: &mut Probes<'_, P>,
        report: &mut RunReport,
    ) {
        if pending.is_empty() {
            return;
        }
        let started = Instant::now();
        report.removal_batches += 1;
        probes.open_files.renew();
        for (published, transcript) in pending.drain(..).zip(transcripts.drain(..)) {
            let Some((source, destination)) = self.roots.for_transcript(&transcript) else {
                report.skip(
                    &transcript,
                    SkipReason::UnsafePath,
                    "provider root failed validation",
                );
                continue;
            };
            let confinement = archive::Confinement {
                source,
                destination,
            };
            match archive::remove_published(
                self.index,
                probes.open_files,
                &transcript,
                &confinement,
                published.before,
            ) {
                Ok(()) => {
                    let done = published.archived;
                    report.bytes_in += done.bytes_in;
                    report.bytes_out += done.bytes_out;
                    if done.resumed {
                        report.resumed += 1;
                    }
                    report.archived.push(ArchivedView {
                        provider: transcript.provider,
                        path: transcript.path.clone(),
                        destination: transcript.destination.clone(),
                        bytes_in: done.bytes_in,
                        bytes_out: done.bytes_out,
                        sha256: done.sha256,
                        resumed: done.resumed,
                    });
                }
                Err(skipped) => {
                    match skipped.reason {
                        SkipReason::OpenByProcess => report.removals_refused_open += 1,
                        SkipReason::OpenCheckUnavailable => {
                            report.removals_refused_unobserved += 1;
                        }
                        SkipReason::ModifiedDuringCompression => {
                            report.removals_refused_changed += 1;
                        }
                        _ => {}
                    }
                    report.skip(&transcript, skipped.reason, &skipped.detail);
                }
            }
        }
        report.phase("transcripts_remove", started.elapsed());
    }
}
