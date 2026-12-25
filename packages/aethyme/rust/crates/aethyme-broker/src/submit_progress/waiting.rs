//! Progress, slot waits and the heartbeat.

use super::*;

impl SubmitProgress {
    /// Something observable happened: a gate line, a wait tick.
    pub(crate) fn progress(&self, line: &str, printed: bool) {
        let Ok(mut shared) = self.shared.lock() else {
            return;
        };
        let now = epoch_ms();
        shared.record.last_progress_at_ms = now;
        shared.record.last_progress = truncate(line, 160);
        if printed {
            shared.last_printed_ms = now;
        }
        drop(shared);
        persist(&self.shared);
    }

    /// Report a wait for the verification slot: where this submit stands and
    /// who holds the slots. Prints and records one line.
    pub(crate) fn report_slot_wait(&self, main_root: &Path, waited: Duration) {
        let session_id = self
            .shared
            .lock()
            .map(|shared| shared.record.session_id)
            .unwrap_or_default();
        let position = in_flight_submits(main_root, epoch_ms())
            .into_iter()
            .find(|submit| submit.session_id == session_id)
            .and_then(|submit| submit.position);
        let mut line = format!(
            "submit waiting for a verification slot ({})",
            duration_label(waited.as_millis() as i64)
        );
        if let Some(position) = position {
            line.push_str(": ");
            line.push_str(&describe_position(&position));
        }
        eprintln!("{line}");
        self.progress(&line, true);
    }
}

/// Print one line when the submit has been silent for `interval`, so a long
/// step never looks like a hang. It does not count as progress: a stalled
/// step keeps aging toward [`SUBMIT_STALL_AFTER`] while the heartbeat speaks.
pub(super) fn heartbeat_loop(
    shared: &Arc<Mutex<Shared>>,
    stopped: &mpsc::Receiver<()>,
    interval: Duration,
) {
    let tick = interval
        .min(Duration::from_secs(1))
        .max(Duration::from_millis(10));
    loop {
        match stopped.recv_timeout(tick) {
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            _ => return,
        }
        let Ok(mut state) = shared.lock() else {
            return;
        };
        let now = epoch_ms();
        if now.saturating_sub(state.last_printed_ms) < interval.as_millis() as i64 {
            continue;
        }
        state.last_printed_ms = now;
        let record = &state.record;
        let mut line = format!(
            "submit still running: {} for {} (total {}",
            record.phase,
            duration_label(now - record.phase_started_at_ms),
            duration_label(now - record.started_at_ms)
        );
        line.push_str(&format!(
            "; last progress {} ago)",
            duration_label(now - record.last_progress_at_ms)
        ));
        eprintln!("{line}");
    }
}

pub(super) fn persist(shared: &Arc<Mutex<Shared>>) {
    let Ok(shared) = shared.lock() else {
        return;
    };
    let Ok(bytes) = serde_json::to_vec(&shared.record) else {
        return;
    };
    let target = shared.path.clone();
    crate::warn_unrecorded(
        "record submit progress",
        crate::atomic_file::with_synced_temporary(&target, &bytes, |temporary| {
            std::fs::rename(temporary, &target)
        }),
    );
}
