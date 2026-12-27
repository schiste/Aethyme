//! The holder record's readable form.

use super::*;

impl WriterHolder {
    /// How the holder's command reads on a command line.
    pub(crate) fn command_line(&self) -> String {
        if self.command == "unknown" {
            return "unknown command".to_owned();
        }
        format!("aethyme broker {}", self.command.replace('.', " "))
    }

    pub(crate) fn held_for(&self, now_ms: i64) -> Duration {
        Duration::from_millis(u64::try_from(now_ms.saturating_sub(self.since_ms)).unwrap_or(0))
    }

    /// "pid 123 (`aethyme broker gc __trash-catchup`) for 42 s"
    pub(crate) fn describe(&self, now_ms: i64) -> String {
        format!(
            "pid {} (`{}`) for {} s",
            self.pid,
            self.command_line(),
            self.held_for(now_ms).as_secs()
        )
    }
}
