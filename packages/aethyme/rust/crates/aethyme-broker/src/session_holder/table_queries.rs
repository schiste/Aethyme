//! One process of a snapshot.

use super::*;

impl ProcessTable {
    /// The process `pid`, if it is in the table.
    pub fn process(&self, pid: i64) -> Option<AgentProcess> {
        self.rows.get(&pid).map(|row| AgentProcess {
            pid,
            started: row.started.clone(),
            command: row.args(pid).to_owned(),
        })
    }

    /// When the process `pid` started, in epoch milliseconds (whole
    /// seconds, as `ps -o lstart` shows them): the kernel's number for a
    /// native row, the parsed `lstart` text for a `ps` row. `None` when `pid`
    /// is not listed or its start cannot be read exactly, whatever the
    /// locale the text was printed in.
    pub(crate) fn start_epoch_ms(&self, pid: i64) -> Option<i64> {
        let row = self.rows.get(&pid)?;
        match row.started_epoch_s {
            Some(seconds) => seconds.checked_mul(1_000),
            None => lstart_epoch_ms(&row.started),
        }
    }

    /// Whether this table proves gone the process recorded as `pid` started
    /// at `started_ms` ([`Self::start_epoch_ms`] units): no process has the
    /// pid, or the one that has it provably started at another time. An
    /// unknown record (pid or start not positive) or a listed process whose
    /// start cannot be read proves nothing.
    ///
    /// Two readings of one start can disagree a little: the Linux direct
    /// read (`btime` plus ticks) and `ps` by up to a second, and a `ps`
    /// text read back in the repeated daylight-saving hour by exactly one
    /// hour. Neither is another process: only a start more than
    /// [`START_MATCH_TOLERANCE_MS`] away, and not exactly an hour away, is.
    pub(crate) fn proves_gone(&self, pid: i64, started_ms: i64) -> bool {
        if pid <= 0 || started_ms <= 0 {
            return false;
        }
        if !self.rows.contains_key(&pid) {
            return true;
        }
        self.start_epoch_ms(pid)
            .is_some_and(|listed| starts_differ(listed, started_ms))
    }

    /// Whether `process` is still running: same pid and same start time.
    pub fn is_alive(&self, process: &AgentProcess) -> bool {
        self.rows
            .get(&process.pid)
            .is_some_and(|row| row.started == process.started)
    }
}
