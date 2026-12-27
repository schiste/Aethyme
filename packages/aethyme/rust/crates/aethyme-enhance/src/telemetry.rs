//! Repo-local experience telemetry — byte-parity port of
//! `src/indexing/experience_telemetry.py` (event append, summaries,
//! wrapper-invocation recording, status artifacts). Since the Phase 3
//! flip the standalone telemetry CLI commands dispatch here too.
//!
//! Parity-first: events carry real wall-clock timestamps and the exact
//! Python `json.dumps` (compact, `", "` separators) line shape.
//!
//! ## On-disk format & versioning (Phase 3 decision, 2026-07-29)
//!
//! The ledger is JSONL: one event object per line, appended, never
//! rewritten. Every row's **first key** is
//! `"schema_version": "aethyme-experience-telemetry-v1"` — written by
//! the Python implementation since v1 and preserved verbatim by this
//! port. That per-row field IS the version mechanism:
//!
//! - real repos already have files full of such rows, and this reader
//!   parses them unchanged (readers key off `event_type`/`payload` and
//!   tolerate unknown fields and unknown event types);
//! - a first-line file header was rejected because it would break the
//!   "every line is an event" contract both readers rely on, breaks
//!   append-only concurrency (two writers would race to write the
//!   header), and would not survive log truncation/rotation;
//! - future format changes bump the per-row `schema_version`; readers
//!   detect rows they do not understand by that field. The transition
//!   Python reader ignored the field entirely, so v1 rows written by
//!   either implementation remain mutually readable.

use crate::artifact::ensure_no_symlink_in_path;
use crate::onboarding::{
    override_freshness, validate_onboarding_schema, ACT_STARTER_JSON_PATH, ONBOARDING_JSON_PATH,
};
use crate::pyjson::{self, Value};
use crate::timeutil::now_iso_utc;
use crate::util::{py_splitlines, resolve_path};
use std::path::Path;

mod events;
mod fields;
mod latest;
mod markdown;
mod payloads;
mod projections;
mod status;
mod suggestions;

pub use events::append_event;
pub use events::detailed_report;
pub use events::record_wrapper_invocation;
pub use events::summarize_events;
use fields::obj;
use fields::py_yes_no;
use fields::req;
use latest::latest_act_payload;
use latest::latest_onboarding_payload;
pub use markdown::render_status_artifacts;
pub use markdown::render_status_markdown;
pub use markdown::write_status_artifacts;
pub use payloads::act_summary_payload;
pub use payloads::event_payload_from_generated_artifacts;
pub use payloads::onboarding_summary_payload;
pub use status::build_status_artifact;
use status::derive_kpis;
use suggestions::recommended_next_action;
use suggestions::suggestions_from_signals;

pub const TELEMETRY_LOG_PATH: &str = ".aethyme/generated/experience-telemetry.jsonl";

pub const STATUS_JSON_PATH: &str = ".aethyme/generated/experience-status.json";

pub const STATUS_MARKDOWN_PATH: &str = ".aethyme/generated/experience-status.md";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedStatusArtifact {
    pub path: &'static str,
    pub bytes: Vec<u8>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture_repo(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "aethyme-enhance-telemetry-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn append_and_summarize_round_trip() {
        let repo = fixture_repo("append");
        let mut payload = Value::object();
        payload.set("force", Value::Bool(true));
        append_event(&repo, "enhance.deploy", payload).unwrap();
        let line = std::fs::read_to_string(repo.join(TELEMETRY_LOG_PATH)).unwrap();
        // Compact separators with spaces — Python's default dumps shape.
        assert!(line.starts_with(
            "{\"schema_version\": \"aethyme-experience-telemetry-v1\", \"event_type\": \"enhance.deploy\", \"timestamp\": \""
        ));
        assert!(line.contains("\"payload\": {\"force\": true}"));
        let summary = summarize_events(&repo).unwrap();
        assert_eq!(summary.get("event_count"), Some(&Value::Int(1)));
        assert_eq!(
            summary.get("last_event_type").and_then(Value::as_str),
            Some("enhance.deploy")
        );
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn record_wrapper_invocation_shapes_payload_like_python() {
        let repo = fixture_repo("wrapper");
        // With details.
        let mut details = Value::object();
        details.set("source", Value::str("wrapper"));
        record_wrapper_invocation(&repo, "aethyme-explore", Some(details)).unwrap();
        // Empty details map → Python's `parsed_details or None` drops it.
        record_wrapper_invocation(&repo, "aethyme-sessionstart-hook", Some(Value::object()))
            .unwrap();
        let text = std::fs::read_to_string(repo.join(TELEMETRY_LOG_PATH)).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains(
            "\"payload\": {\"wrapper_name\": \"aethyme-explore\", \"details\": {\"source\": \"wrapper\"}}"
        ));
        assert!(lines[1].contains("\"payload\": {\"wrapper_name\": \"aethyme-sessionstart-hook\"}"));

        let report = detailed_report(&repo).unwrap();
        let invocations = report.get("wrapper_invocations").unwrap();
        assert_eq!(invocations.get("aethyme-explore"), Some(&Value::Int(1)));
        assert_eq!(
            invocations.get("aethyme-sessionstart-hook"),
            Some(&Value::Int(1))
        );
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn reader_parses_rows_written_by_the_python_implementation() {
        // Verbatim rows captured from a real dogfood-repo ledger written
        // by `src/indexing/experience_telemetry.py` (v1 format), plus the
        // tolerated degradations: blank lines, invalid JSON, a missing
        // event_type, and an unknown future schema_version row.
        let repo = fixture_repo("compat");
        let log_path = repo.join(TELEMETRY_LOG_PATH);
        std::fs::create_dir_all(log_path.parent().unwrap()).unwrap();
        std::fs::write(
            &log_path,
            concat!(
                "{\"schema_version\": \"aethyme-experience-telemetry-v1\", \"event_type\": \"enhance.deploy\", \"timestamp\": \"2026-07-20T09:15:02+00:00\", \"repo_path\": \"/tmp/demo\", \"payload\": {\"force\": true, \"actions\": 12}}\n",
                "\n",
                "{\"schema_version\": \"aethyme-experience-telemetry-v1\", \"event_type\": \"wrapper.invocation\", \"timestamp\": \"2026-07-20T09:16:40+00:00\", \"repo_path\": \"/tmp/demo\", \"payload\": {\"wrapper_name\": \"aethyme-explore\", \"details\": {\"source\": \"wrapper\"}}}\n",
                "not json at all\n",
                "{\"timestamp\": \"2026-07-20T09:17:00+00:00\", \"payload\": {}}\n",
                "{\"schema_version\": \"aethyme-experience-telemetry-v9\", \"event_type\": \"future.event\", \"payload\": {\"x\": 1}}\n",
            ),
        )
        .unwrap();

        let summary = summarize_events(&repo).unwrap();
        assert_eq!(summary.get("event_count"), Some(&Value::Int(5)));
        let by_type = summary.get("by_type").unwrap();
        assert_eq!(by_type.get("enhance.deploy"), Some(&Value::Int(1)));
        assert_eq!(by_type.get("wrapper.invocation"), Some(&Value::Int(1)));
        assert_eq!(by_type.get("invalid_json"), Some(&Value::Int(1)));
        assert_eq!(by_type.get("unknown"), Some(&Value::Int(1)));
        assert_eq!(by_type.get("future.event"), Some(&Value::Int(1)));

        let report = detailed_report(&repo).unwrap();
        assert_eq!(
            report
                .get("wrapper_invocations")
                .unwrap()
                .get("aethyme-explore"),
            Some(&Value::Int(1))
        );
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn status_artifact_flags_missing_wrapper_usage() {
        let repo = fixture_repo("status");
        let mut payload = Value::object();
        payload.set("force", Value::Bool(false));
        append_event(&repo, "enhance.deploy", payload).unwrap();
        projections::FRESHNESS_CHECKS.with(|count| count.set(0));
        let status = write_status_artifacts(&repo).unwrap();
        assert_eq!(projections::FRESHNESS_CHECKS.with(|count| count.get()), 1);
        assert_eq!(
            std::fs::read_to_string(repo.join(STATUS_JSON_PATH)).unwrap(),
            format!("{}\n", pyjson::dumps_indent2(&status))
        );
        let signals = status.get("signals").unwrap().as_array().unwrap();
        assert!(signals.iter().any(
            |s| s.get("code").and_then(Value::as_str) == Some("enhanced_but_no_wrapper_usage")
        ));
        let markdown = std::fs::read_to_string(repo.join(STATUS_MARKDOWN_PATH)).unwrap();
        assert_eq!(markdown, render_status_markdown(&status).unwrap());
        assert!(markdown.contains("# Aethyme Experience Status"));
        assert!(markdown.contains("- Enhancement installed: `yes`"));
        std::fs::remove_dir_all(&repo).unwrap();
    }
}
