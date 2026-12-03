//! Structured broker audit events and the append-only JSONL mirror.

use std::fs::{self, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BrokerStage {
    WorkspaceCreate,
    AgentExec,
    RebaseSync,
    ConflictDetected,
    ConflictResolved,
    GateRun,
    TrainAssemble,
    TrainBisect,
    PrPush,
}

impl BrokerStage {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WorkspaceCreate => "workspace_create",
            Self::AgentExec => "agent_exec",
            Self::RebaseSync => "rebase_sync",
            Self::ConflictDetected => "conflict_detected",
            Self::ConflictResolved => "conflict_resolved",
            Self::GateRun => "gate_run",
            Self::TrainAssemble => "train_assemble",
            Self::TrainBisect => "train_bisect",
            Self::PrPush => "pr_push",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BrokerOutcome {
    Ok,
    Conflict,
    GateFailed,
    Bisected,
    Timeout,
    Error,
}

impl BrokerOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Conflict => "conflict",
            Self::GateFailed => "gate_failed",
            Self::Bisected => "bisected",
            Self::Timeout => "timeout",
            Self::Error => "error",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BrokerEvent {
    pub event_id: i64,
    pub ts_utc: String,
    pub trace_id: String,
    pub session_id: Option<i64>,
    pub train_id: Option<String>,
    pub jj_change_id: Option<String>,
    pub stage: BrokerStage,
    pub outcome: BrokerOutcome,
    pub duration_ms: i64,
    pub base_target_sha: Option<String>,
    pub head_commit_sha: Option<String>,
    pub files_touched_count: i64,
    pub conflicted_files_json: Vec<String>,
    pub metadata_json: Value,
}

#[derive(Clone, Debug)]
pub struct NewBrokerEvent {
    pub trace_id: Option<String>,
    pub session_id: Option<i64>,
    pub train_id: Option<String>,
    pub jj_change_id: Option<String>,
    pub stage: BrokerStage,
    pub outcome: BrokerOutcome,
    pub duration_ms: i64,
    pub base_target_sha: Option<String>,
    pub head_commit_sha: Option<String>,
    pub files_touched_count: i64,
    pub conflicted_files: Vec<String>,
    pub metadata: Value,
}

impl NewBrokerEvent {
    pub fn new(stage: BrokerStage, outcome: BrokerOutcome, duration_ms: i64) -> Self {
        Self {
            trace_id: None,
            session_id: None,
            train_id: None,
            jj_change_id: None,
            stage,
            outcome,
            duration_ms: duration_ms.max(0),
            base_target_sha: None,
            head_commit_sha: None,
            files_touched_count: 0,
            conflicted_files: Vec::new(),
            metadata: Value::Object(Default::default()),
        }
    }
}

pub(crate) fn utc_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

pub(crate) fn format_utc_ms(epoch_ms: i64) -> String {
    let days = epoch_ms.div_euclid(86_400_000);
    let day_ms = epoch_ms.rem_euclid(86_400_000);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    let hour = day_ms / 3_600_000;
    let minute = day_ms / 60_000 % 60;
    let second = day_ms / 1_000 % 60;
    let millisecond = day_ms % 1_000;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millisecond:03}Z")
}

pub(crate) fn parse_utc_ms(value: &str) -> Option<i64> {
    let (date, time) = value.split_once('T')?;
    let mut date = date.split('-');
    let year = date.next()?.parse::<i64>().ok()?;
    let month = date.next()?.parse::<i64>().ok()?;
    let day = date.next()?.parse::<i64>().ok()?;
    if date.next().is_some() {
        return None;
    }
    let time = time.strip_suffix('Z')?;
    let (whole, fractional) = time.split_once('.')?;
    let mut whole = whole.split(':');
    let hour = whole.next()?.parse::<i64>().ok()?;
    let minute = whole.next()?.parse::<i64>().ok()?;
    let second = whole.next()?.parse::<i64>().ok()?;
    if whole.next().is_some() || fractional.len() != 3 || !(0..24).contains(&hour) {
        return None;
    }
    if !(0..60).contains(&minute) || !(0..60).contains(&second) {
        return None;
    }
    let millisecond = fractional.parse::<i64>().ok()?;
    if !(0..1_000).contains(&millisecond) {
        return None;
    }
    Some(
        days_from_civil(year, month, day)? * 86_400_000
            + hour * 3_600_000
            + minute * 60_000
            + second * 1_000
            + millisecond,
    )
}

#[derive(Clone, Copy)]
struct EventSinkConfig {
    max_bytes: u64,
}

impl EventSinkConfig {
    fn load(repository_root: &Path) -> Self {
        let max_bytes =
            crate::config_source::read_config_toml(&repository_root.join(".aethyme"), "config")
                .ok()
                .flatten()
                .and_then(|(_, text)| text.parse::<toml::Value>().ok())
                .and_then(|value| {
                    value
                        .get("telemetry")?
                        .get("events_rotation_bytes")?
                        .as_integer()
                })
                .and_then(|value| u64::try_from(value).ok())
                .filter(|value| *value >= 1_024)
                .unwrap_or(16 * 1024 * 1024);
        Self { max_bytes }
    }
}

/// Append one complete JSON object under a host-local lock. Rotation renames
/// the old file; it never rewrites or prunes recorded event lines.
pub(crate) fn append_jsonl_event(repository_root: &Path, event: &BrokerEvent) -> io::Result<()> {
    let directory = repository_root.join(".aethyme/telemetry");
    fs::create_dir_all(&directory)?;
    let _lock = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(directory.join(".events.lock"))?;
    _lock.lock()?;

    let active = directory.join("events.jsonl");
    if cursor_at_least(&directory, event.event_id)? {
        return Ok(());
    }

    let mut line = serde_json::to_vec(event).map_err(io::Error::other)?;
    line.push(b'\n');
    if finish_interrupted_append(&active, &line)? {
        return write_cursor(&directory, event.event_id);
    }
    let append_timestamp = format_utc_ms(utc_now_ms());
    let append_day = parse_utc_ms(&append_timestamp)
        .unwrap_or_default()
        .div_euclid(86_400_000);
    let rotate = fs::metadata(&active)
        .map(|metadata| {
            let size_limit = metadata.len().saturating_add(line.len() as u64)
                > EventSinkConfig::load(repository_root).max_bytes;
            let old_day = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|time| i64::try_from(time.as_secs() / 86_400).unwrap_or(i64::MAX));
            size_limit || old_day.is_some_and(|old| old != append_day)
        })
        .unwrap_or(false);
    if rotate && fs::metadata(&active).is_ok_and(|metadata| metadata.len() > 0) {
        rotate_active_file(
            &directory,
            &active,
            append_timestamp.get(..10).unwrap_or("unknown"),
        )?;
    }

    let file = OpenOptions::new().create(true).append(true).open(&active)?;
    let mut writer = BufWriter::new(file);
    writer.write_all(&line)?;
    writer.flush()?;
    writer.get_ref().sync_data()?;
    write_cursor(&directory, event.event_id)
}

/// Recover a write that reached the log before the cursor was advanced.
/// Inspect at most one event's worth of bytes and preserve all existing bytes.
fn finish_interrupted_append(active: &Path, line: &[u8]) -> io::Result<bool> {
    let mut file = match OpenOptions::new().read(true).append(true).open(active) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let file_size = file.metadata()?.len();
    let start = file_size.saturating_sub(line.len() as u64 + 1);
    file.seek(SeekFrom::Start(start))?;
    let mut suffix = vec![0; (file_size - start) as usize];
    file.read_exact(&mut suffix)?;
    if suffix.ends_with(line) {
        let boundary = suffix.len() - line.len();
        if (boundary == 0 && start == 0) || (boundary > 0 && suffix[boundary - 1] == b'\n') {
            file.sync_data()?;
            return Ok(true);
        }
    }
    if suffix.is_empty() || suffix.ends_with(b"\n") {
        return Ok(false);
    }

    let fragment = match suffix.iter().rposition(|byte| *byte == b'\n') {
        Some(index) => &suffix[index + 1..],
        None if start == 0 => suffix.as_slice(),
        None => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "incomplete JSONL event exceeds the next outbox record",
            ));
        }
    };
    let remaining = line.strip_prefix(fragment).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "incomplete JSONL event does not match the next outbox record",
        )
    })?;
    file.write_all(remaining)?;
    file.sync_data()?;
    Ok(true)
}

fn cursor_at_least(directory: &Path, event_id: i64) -> io::Result<bool> {
    let path = directory.join(".events.cursor");
    match fs::read_to_string(path) {
        Ok(value) => Ok(value
            .trim()
            .parse::<i64>()
            .is_ok_and(|seen| seen >= event_id)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn write_cursor(directory: &Path, event_id: i64) -> io::Result<()> {
    let temporary = directory.join(".events.cursor.tmp");
    fs::write(&temporary, event_id.to_string())?;
    fs::rename(temporary, directory.join(".events.cursor"))
}

fn rotate_active_file(directory: &Path, active: &Path, date: &str) -> io::Result<()> {
    let compact_date = date.replace('-', "");
    for sequence in 1..u32::MAX {
        let rotated = directory.join(format!("events-{compact_date}-{sequence:04}.jsonl"));
        if !rotated.exists() {
            return fs::rename(active, rotated);
        }
    }
    Err(io::Error::other("event log rotation sequence exhausted"))
}

fn days_from_civil(year: i64, month: i64, day: i64) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    Some(era * 146_097 + day_of_era - 719_468)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_timestamp_has_millisecond_precision() {
        assert_eq!(format_utc_ms(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(format_utc_ms(1_234), "1970-01-01T00:00:01.234Z");
        assert_eq!(format_utc_ms(-1), "1969-12-31T23:59:59.999Z");
        assert_eq!(parse_utc_ms("1970-01-01T00:00:01.234Z"), Some(1_234));
        assert_eq!(parse_utc_ms("1969-12-31T23:59:59.999Z"), Some(-1));
    }

    fn sample_event() -> BrokerEvent {
        BrokerEvent {
            event_id: 1,
            ts_utc: "2026-01-01T00:00:00.000Z".into(),
            trace_id: "trace-test".into(),
            session_id: Some(1),
            train_id: None,
            jj_change_id: None,
            stage: BrokerStage::WorkspaceCreate,
            outcome: BrokerOutcome::Ok,
            duration_ms: 2,
            base_target_sha: Some("abc".into()),
            head_commit_sha: None,
            files_touched_count: 0,
            conflicted_files_json: vec![],
            metadata_json: Value::Object(Default::default()),
        }
    }

    #[test]
    fn sink_recovers_complete_and_partial_appends_after_cursor_loss() {
        for missing_bytes in [0, 1, 120] {
            let repository = tempfile::tempdir().unwrap();
            let first = sample_event();
            append_jsonl_event(repository.path(), &first).unwrap();

            let mut second = first.clone();
            second.event_id = 2;
            let mut record = serde_json::to_vec(&second).unwrap();
            record.push(b'\n');
            let directory = repository.path().join(".aethyme/telemetry");
            let active = directory.join("events.jsonl");
            OpenOptions::new()
                .append(true)
                .open(&active)
                .unwrap()
                .write_all(&record[..record.len() - missing_bytes])
                .unwrap();

            append_jsonl_event(repository.path(), &second).unwrap();

            let observed: Vec<Value> = fs::read_to_string(&active)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(
                observed,
                serde_json::json!([first, second])
                    .as_array()
                    .unwrap()
                    .as_slice()
            );
            assert_eq!(
                fs::read_to_string(directory.join(".events.cursor")).unwrap(),
                "2"
            );
        }
    }

    #[test]
    fn sink_appends_valid_json_and_rotates_when_size_limit_is_crossed() {
        let repository = tempfile::tempdir().unwrap();
        let telemetry = repository.path().join(".aethyme");
        fs::create_dir_all(&telemetry).unwrap();
        fs::write(
            telemetry.join("config.toml"),
            "[telemetry]\nevents_rotation_bytes = 1024\n",
        )
        .unwrap();

        let mut event = sample_event();
        append_jsonl_event(repository.path(), &event).unwrap();
        event.event_id = 2;
        event.metadata_json = serde_json::json!({"payload": "x".repeat(1_200)});
        append_jsonl_event(repository.path(), &event).unwrap();

        let directory = repository.path().join(".aethyme/telemetry");
        let active = fs::read_to_string(directory.join("events.jsonl")).unwrap();
        let parsed: Value = serde_json::from_str(active.lines().next().unwrap()).unwrap();
        assert_eq!(parsed["event_id"], 2);
        let append_date = format_utc_ms(utc_now_ms())
            .get(..10)
            .unwrap()
            .replace('-', "");
        assert!(
            fs::read_dir(directory)
                .unwrap()
                .filter_map(Result::ok)
                .any(|entry| entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(&format!("events-{append_date}-")))
        );
    }

    #[test]
    fn delayed_events_do_not_rotate_once_per_event_based_on_old_timestamps() {
        let repository = tempfile::tempdir().unwrap();
        let event = sample_event();
        append_jsonl_event(repository.path(), &event).unwrap();
        let mut next = event.clone();
        next.event_id = 2;
        append_jsonl_event(repository.path(), &next).unwrap();

        let directory = repository.path().join(".aethyme/telemetry");
        assert_eq!(
            fs::read_to_string(directory.join("events.jsonl"))
                .unwrap()
                .lines()
                .count(),
            2
        );
        assert!(
            fs::read_dir(directory)
                .unwrap()
                .filter_map(Result::ok)
                .all(|entry| !entry.file_name().to_string_lossy().starts_with("events-"))
        );
    }
}
