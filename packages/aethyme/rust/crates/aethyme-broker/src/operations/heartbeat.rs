//! The heartbeat of a running operation.

use super::*;

#[derive(Debug, Clone)]
pub(super) struct OperationHeartbeatState {
    pub(super) phase: String,
    pub(super) progress: String,
    pub(super) last_progress_at: i64,
    pub(super) output_bytes: u64,
}

pub(super) struct OperationHeartbeat {
    pub(super) progress_file: tempfile::NamedTempFile,
    pub(super) stop: Option<mpsc::Sender<()>>,
    pub(super) thread: Option<JoinHandle<()>>,
    pub(super) state: Arc<Mutex<OperationHeartbeatState>>,
    pub(super) consumed: Arc<Mutex<usize>>,
}

impl OperationHeartbeat {
    pub(super) fn start(db_path: &Path, operation_id: i64, phase: &str) -> Option<Self> {
        let run_dir = db_path.parent()?.join("run/operations");
        std::fs::create_dir_all(&run_dir).ok()?;
        let progress_file = tempfile::Builder::new()
            .prefix(&format!("operation-{operation_id}-"))
            .suffix(".progress")
            .tempfile_in(run_dir)
            .ok()?;
        let progress_path = progress_file.path().to_path_buf();
        let state = Arc::new(Mutex::new(OperationHeartbeatState {
            phase: phase.into(),
            progress: "provider command started".into(),
            last_progress_at: unix_now_ms(),
            output_bytes: 0,
        }));
        let consumed = Arc::new(Mutex::new(0usize));
        let (stop_tx, stop_rx) = mpsc::channel();
        let thread_state = Arc::clone(&state);
        let thread_consumed = Arc::clone(&consumed);
        let thread_db_path = db_path.to_path_buf();
        let thread = thread::Builder::new()
            .name(format!("aethyme-operation-heartbeat-{operation_id}"))
            .spawn(move || {
                let mut write_failures: u32 = 0;
                loop {
                    match stop_rx.recv_timeout(OPERATION_HEARTBEAT_INTERVAL) {
                        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                            if let Ok(mut consumed) = thread_consumed.lock() {
                                consume_progress_file(&progress_path, &mut consumed, &thread_state);
                            }
                            break;
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                    if let Ok(mut consumed) = thread_consumed.lock() {
                        consume_progress_file(&progress_path, &mut consumed, &thread_state);
                    }
                    let now = unix_now_ms();
                    let snapshot = thread_state.lock().ok().map(|state| state.clone());
                    let Some(snapshot) = snapshot else {
                        continue;
                    };
                    let liveness = json!({
                        "schema_version": OPERATION_LIVENESS_SCHEMA_VERSION,
                        "write_failures": write_failures,
                        "phase": snapshot.phase,
                        "progress": snapshot.progress,
                        "heartbeat_at": now,
                        "progress_at": snapshot.last_progress_at,
                        "output_bytes": snapshot.output_bytes,
                        "heartbeat_interval_ms": OPERATION_HEARTBEAT_INTERVAL.as_millis(),
                        "stall_after_ms": OPERATION_STALL_AFTER.as_millis(),
                    });
                    // Persisting can fail for reasons that say nothing about
                    // this operation -- a sibling worktree's binary moved the
                    // schema, or SQLite stayed busy past its timeout. Those
                    // must not accumulate into "the holder died", so the count
                    // of consecutive failures rides along and a reader treats a
                    // gap it can explain as unknown rather than stale.
                    let persisted = crate::BrokerStore::open(&thread_db_path)
                        .ok()
                        .and_then(|mut store| {
                            store
                                .update_coordinated_operation_liveness(operation_id, &liveness)
                                .ok()
                        })
                        .is_some();
                    if persisted {
                        write_failures = 0;
                    } else {
                        write_failures = write_failures.saturating_add(1);
                    }
                }
            })
            .ok()?;
        let heartbeat = Self {
            progress_file,
            stop: Some(stop_tx),
            thread: Some(thread),
            state,
            consumed,
        };
        append_progress_event(heartbeat.progress_file.path(), phase, Some(phase));
        Some(heartbeat)
    }

    pub(super) fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for OperationHeartbeat {
    fn drop(&mut self) {
        self.stop();
    }
}
