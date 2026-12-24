//! Structured broker audit events and the append-only JSONL mirror.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

mod cursor;
mod names;
mod sink;
mod time;

use cursor::cursor_at_least;
use cursor::rotate_active_file;
use cursor::write_cursor;
pub(crate) use sink::append_jsonl_event;
pub(crate) use time::format_utc_ms;
pub(crate) use time::parse_utc_ms;
pub(crate) use time::utc_now_ms;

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

#[derive(Clone, Copy)]
struct EventSinkConfig {
    max_bytes: u64,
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
