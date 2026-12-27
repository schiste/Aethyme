//! Starting a record and entering phases.

use super::*;

impl SubmitProgress {
    /// Start recording, with a stderr heartbeat every `interval` of silence.
    pub(crate) fn start(main_root: &Path, session_id: i64, interval: Duration) -> Self {
        let now = epoch_ms();
        COMPLETED_PHASE_TIMINGS.with(|timings| *timings.borrow_mut() = None);
        let shared = Arc::new(Mutex::new(Shared {
            path: submits_dir(main_root).join(format!("session-{session_id}.json")),
            record: SubmitProgressRecord {
                session_id,
                pid: i64::from(std::process::id()),
                started_at_ms: now,
                phase: "starting".into(),
                phase_started_at_ms: now,
                last_progress_at_ms: now,
                last_progress: String::new(),
            },
            last_printed_ms: now,
            phase_started: Instant::now(),
            timing_phase: "starting".into(),
            phase_timings_ms: std::collections::BTreeMap::new(),
        }));
        persist(&shared);
        let (stop, stopped) = mpsc::channel::<()>();
        let heartbeat_shared = Arc::clone(&shared);
        let heartbeat = std::thread::Builder::new()
            .name("submit-heartbeat".into())
            .spawn(move || heartbeat_loop(&heartbeat_shared, &stopped, interval))
            .ok();
        Self {
            shared,
            stop: Some(stop),
            heartbeat,
        }
    }

    /// Enter a new phase. Counts as progress.
    pub(crate) fn phase(&self, phase: &str) {
        let Ok(mut shared) = self.shared.lock() else {
            return;
        };
        let now = epoch_ms();
        Self::advance_timing(&mut shared, phase);
        shared.record.phase = phase.to_string();
        shared.record.phase_started_at_ms = now;
        shared.record.last_progress_at_ms = now;
        drop(shared);
        persist(&self.shared);
    }

    fn advance_timing(shared: &mut Shared, phase: &str) {
        let previous_phase = shared.timing_phase.clone();
        let elapsed = shared.phase_started.elapsed();
        add_phase_duration(&mut shared.phase_timings_ms, &previous_phase, elapsed);
        shared.phase_started = Instant::now();
        shared.timing_phase = phase.to_string();
    }

    /// Split a timing phase without changing the externally visible slot state.
    pub(crate) fn subphase(&self, phase: &str) {
        if let Ok(mut shared) = self.shared.lock() {
            Self::advance_timing(&mut shared, phase);
        }
    }
}
