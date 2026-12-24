//! Reading and finishing a heartbeat.

use super::*;

impl OperationHeartbeat {
    pub(super) fn path(&self) -> &Path {
        self.progress_file.path()
    }

    pub(super) fn liveness(&self, heartbeat_at: i64) -> serde_json::Value {
        let state = self
            .state
            .lock()
            .ok()
            .map(|state| state.clone())
            .unwrap_or_else(|| OperationHeartbeatState {
                phase: "unknown".into(),
                progress: "heartbeat state unavailable".into(),
                last_progress_at: heartbeat_at,
                output_bytes: 0,
            });
        json!({
            "schema_version": 1,
            "phase": state.phase,
            "progress": state.progress,
            "heartbeat_at": heartbeat_at,
            "progress_at": state.last_progress_at,
            "output_bytes": state.output_bytes,
            "heartbeat_interval_ms": OPERATION_HEARTBEAT_INTERVAL.as_millis(),
            "stall_after_ms": OPERATION_STALL_AFTER.as_millis(),
        })
    }

    pub(super) fn finish(&mut self) -> serde_json::Value {
        if let Ok(mut consumed) = self.consumed.lock() {
            consume_progress_file(self.progress_file.path(), &mut consumed, &self.state);
        }
        self.stop();
        self.liveness(unix_now_ms())
    }
}
