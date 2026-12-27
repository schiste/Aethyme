//! The lock holder record on disk.

use super::*;

/// Who holds a write lock, written next to the lock file by every exclusive
/// holder, journaled or not. The journal names coordinated operations; this
/// also names maintenance, which has no row.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct LockHolderRecord {
    pub schema_version: u32,
    /// `coordinated_operation` or `git_maintenance_lock_apply`; binaries before
    /// 0.8.90 also wrote `submit_plan_reuse`.
    pub kind: String,
    /// The holder's command words, without options or operands that follow one.
    pub command: String,
    pub pid: u32,
    pub session_id: Option<i64>,
    pub operation_id: Option<i64>,
    pub acquired_at_ms: i64,
    /// What the holder is doing now (`RepositoryWriteLock::record_phase`);
    /// absent until a holder names one, and in records written before 0.8.90.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    /// When `phase` began, in epoch milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase_started_at_ms: Option<i64>,
}

impl LockHolderRecord {
    pub(super) fn current(
        kind: &str,
        session_id: Option<i64>,
        operation_id: Option<i64>,
        acquired_at_ms: i64,
    ) -> Self {
        Self {
            schema_version: 1,
            kind: kind.to_owned(),
            command: current_command_words(),
            pid: std::process::id(),
            session_id,
            operation_id,
            acquired_at_ms,
            phase: None,
            phase_started_at_ms: None,
        }
    }

    pub(super) fn describe(&self, now_ms: i64) -> String {
        let mut owner = format!("pid {}", self.pid);
        if let Some(session) = self.session_id {
            owner.push_str(&format!(", session {session}"));
        }
        if let Some(operation) = self.operation_id {
            owner.push_str(&format!(", operation {operation}"));
        }
        let phase = match (&self.phase, self.phase_started_at_ms) {
            (Some(phase), Some(started)) => format!(
                "; now {phase} (for {})",
                humanize_duration(now_ms.saturating_sub(started).max(0) as u64 / 1_000)
            ),
            (Some(phase), None) => format!("; now {phase}"),
            (None, _) => String::new(),
        };
        format!(
            "{} `{}` ({owner}) has held it for {}{phase}",
            self.kind,
            self.command,
            humanize_duration(now_ms.saturating_sub(self.acquired_at_ms).max(0) as u64 / 1_000),
        )
    }
}

/// The program name and the subcommand words before the first option.
fn current_command_words() -> String {
    let mut words = Vec::new();
    for (index, argument) in std::env::args_os().enumerate() {
        let argument = if index == 0 {
            Path::new(&argument)
                .file_name()
                .unwrap_or(argument.as_os_str())
                .to_string_lossy()
                .into_owned()
        } else {
            argument.to_string_lossy().into_owned()
        };
        if index == 0 {
            words.push(argument);
            continue;
        }
        if argument.starts_with('-') || words.len() >= 5 {
            break;
        }
        words.push(argument);
    }
    words.join(" ")
}

pub(super) fn lock_holder_record_path(lock_path: &Path) -> PathBuf {
    lock_path.with_extension("holder.json")
}
