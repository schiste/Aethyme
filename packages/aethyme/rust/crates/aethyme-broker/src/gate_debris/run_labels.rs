//! The labels of one gate run.

use super::*;

/// The labels one gate run hands to its command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateRunLabels {
    pub gate: String,
    pub session_id: Option<i64>,
    pub repository: String,
    pub run: String,
}

impl GateRunLabels {
    /// A fresh run id: the gate's own clock and the worker's pid, hashed, so
    /// two workers that start in the same tick still differ.
    pub fn new(gate: &str, session_id: Option<i64>, repository: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default();
        let seed = format!("{gate}\0{session_id:?}\0{nanos}\0{}", std::process::id());
        let run = hex(&Sha256::digest(seed.as_bytes()))[..16].to_string();
        Self {
            gate: gate.into(),
            session_id,
            repository: repository.into(),
            run,
        }
    }

    /// The `AETHYME_GATE_LABELS` value. A run without a session carries an
    /// empty session label, which the doctor reads as an unknown owner.
    pub fn env_value(&self) -> String {
        format!(
            "{LABEL_GATE}={} {LABEL_SESSION}={} {LABEL_REPO}={} {LABEL_RUN}={}",
            self.gate,
            self.session_id.map(|id| id.to_string()).unwrap_or_default(),
            self.repository,
            self.run
        )
    }
}
