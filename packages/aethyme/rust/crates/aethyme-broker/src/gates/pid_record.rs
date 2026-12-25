//! The gate pid record.

use super::*;

/// What a gate pidfile says about the process group it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GatePidRecord {
    pub(crate) pgid: i32,
    pub(crate) tree: String,
    /// The group leader. Gates are spawned as their own group, so this is
    /// `pgid`; absent from pidfiles written before it was recorded.
    pub(crate) pid: Option<i32>,
    /// The leader's start time, in [`process_start_time`] units. It is what
    /// tells the recorded process apart from a later one that reused its PID.
    pub(crate) start: Option<u64>,
    /// The run id handed to the gate command as `AETHYME_GATE_RUN_ID`, so a
    /// labelled container can be matched to the run that started it (#287).
    /// Absent from pidfiles written before it was recorded.
    pub(crate) run: Option<String>,
    /// The canonical checkout the gate command runs in, so automatic checkout
    /// removal can tell a gate in another checkout from one in the checkout
    /// it is about to delete. Absent from pidfiles written before it was
    /// recorded, which therefore name no checkout ("owner unknown").
    pub(crate) checkout: Option<PathBuf>,
}

impl GatePidRecord {
    /// Whether the recorded leader is still running: same PID and, where the
    /// platform reports it, the same start time.
    pub(crate) fn names_running_process(&self) -> bool {
        let pid = self.pid.unwrap_or(self.pgid);
        match (self.start, process_start_time(pid)) {
            // A different process reusing the PID is not the gate.
            (Some(recorded), Some(live)) => recorded == live,
            (_, Some(_)) => true,
            // No start time on this platform: fall back to existence.
            (_, None) => {
                cfg!(not(any(target_os = "macos", target_os = "linux")))
                    && crate::broker::pid_alive(i64::from(pid))
            }
        }
    }

    pub(super) fn render(&self) -> String {
        let field = |value: Option<String>| value.unwrap_or_else(|| "-".to_string());
        format!(
            "{} {} {} {} {} {}",
            self.pgid,
            self.tree,
            field(self.pid.map(|pid| pid.to_string())),
            field(self.start.map(|start| start.to_string())),
            field(self.run.clone()),
            field(self.checkout.as_deref().map(encode_gate_checkout)),
        )
    }

    pub(crate) fn parse(content: &str) -> Option<Self> {
        let mut parts = content.split_whitespace();
        let pgid = parts.next()?.parse().ok()?;
        let tree = parts.next()?.to_string();
        let pid = parts.next().and_then(|pid| pid.parse().ok());
        let start = parts.next().and_then(|start| start.parse().ok());
        let run = parts.next().filter(|run| *run != "-").map(str::to_string);
        // A sixth field that does not decode names no checkout: the record
        // is then "owner unknown", never attributed elsewhere.
        let checkout = parts.next().and_then(decode_gate_checkout);
        Some(Self {
            pgid,
            tree,
            pid,
            start,
            run,
            checkout,
        })
    }
}
