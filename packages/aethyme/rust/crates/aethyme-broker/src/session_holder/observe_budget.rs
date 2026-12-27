//! Running and parsing `ps` within a budget.

use super::*;

impl ProcessTable {
    #[cfg(test)]
    pub(super) fn snapshot_with_budget(
        command: &mut Command,
        timeout: Duration,
        stream_limit: usize,
    ) -> Option<Self> {
        Self::observe_with_budget(command, timeout, stream_limit).into_table()
    }

    pub(super) fn observe_with_budget(
        command: &mut Command,
        timeout: Duration,
        stream_limit: usize,
    ) -> ProcessTableObservation {
        let output = match crate::bounded_output::output_limited(command, timeout, stream_limit) {
            Ok(crate::bounded_output::LimitedOutput::Completed(output)) => output,
            Ok(_) => return ProcessTableObservation::Failed,
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                // The `ps` child could not be started at all.
                crate::phase_telemetry::add("holder_process_table_ps_denied_spawn", Duration::ZERO);
                return ProcessTableObservation::Denied;
            }
            Err(_) => return ProcessTableObservation::Failed,
        };
        if output.status.success() {
            return ProcessTableObservation::Complete(Self::parse(&String::from_utf8_lossy(
                &output.stdout,
            )));
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("Operation not permitted") || stderr.contains("Permission denied") {
            // `ps` ran and was refused the listing.
            crate::phase_telemetry::add("holder_process_table_ps_denied_stderr", Duration::ZERO);
            ProcessTableObservation::Denied
        } else {
            ProcessTableObservation::Failed
        }
    }

    /// Parse `ps -o pid=,ppid=,lstart=,args=` output. `lstart` is five
    /// whitespace-separated fields (`Mon Oct  5 21:56:54 2026`).
    pub fn parse(text: &str) -> Self {
        let mut rows = HashMap::new();
        for line in text.lines() {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() < 7 {
                continue;
            }
            let (Ok(pid), Ok(ppid)) = (fields[0].parse::<i64>(), fields[1].parse::<i64>()) else {
                continue;
            };
            rows.insert(
                pid,
                ProcessRow {
                    ppid,
                    started: fields[2..7].join(" "),
                    args: std::sync::OnceLock::from(fields[7..].join(" ")),
                    comm: String::new(),
                    started_epoch_s: None,
                },
            );
        }
        Self { rows }
    }
}
