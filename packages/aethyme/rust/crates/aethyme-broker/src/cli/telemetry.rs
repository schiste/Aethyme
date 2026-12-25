//! Command telemetry: the allowlisted command label and the outcome and timing records.

pub use knowledge::run_knowledge;
use std::cell::RefCell;

mod caller;
mod command_details;
mod command_metric;
mod command_surface;
mod cpu_time;
mod engine_metrics;
mod evidence;
mod hook_sample;
mod idle_delivery;
mod knowledge;
mod metric_context;
mod metrics_file;
mod outcome_reason;
mod outcome_record;
mod read_rules;
mod recording_rules;
mod row_fields;

pub(super) use caller::caller_hint;
#[cfg(test)]
use caller::sanitize_process_name;
pub(super) use command_details::set_command_metric_details;
use command_details::take_command_metric_details;
use command_metric::append_command_metric;
pub(super) use command_metric::record_command_metric;
use command_metric::session_for_metric;
pub(super) use command_surface::safe_command_surface;
#[cfg(unix)]
pub(super) use cpu_time::process_cpu_ms;
#[cfg(not(unix))]
pub(super) use cpu_time::process_cpu_ms;
#[cfg(test)]
use engine_metrics::engine_command_label;
#[cfg(test)]
use engine_metrics::engine_command_repository;
pub use engine_metrics::measure_engine_command;
pub(crate) use hook_sample::HookSample;
pub(super) use idle_delivery::idle_delivery_poll;
pub(super) use idle_delivery::mark_idle_delivery_poll;
use metric_context::metric_session;
pub(super) use metric_context::set_metric_repository;
pub(super) use metric_context::set_metric_session;
use metric_context::take_wrapped_command_failure;
pub(super) use metrics_file::command_metric_line;
pub(super) use metrics_file::command_metrics_path;
pub(crate) use metrics_file::record_hook_metric;
use outcome_reason::METRIC_REPOSITORY;
use outcome_reason::METRIC_SESSION_ID;
use outcome_reason::WRAPPED_COMMAND_FAILURE;
pub(super) use outcome_reason::clear_outcome_reason;
pub(super) use outcome_reason::mark_wrapped_command_failure;
pub(super) use outcome_reason::set_outcome_reason;
use outcome_reason::take_outcome_reason;
pub(super) use outcome_record::record_command_outcome;
#[cfg(test)]
use read_rules::SLOW_READ_METRIC_FLOOR;
use read_rules::command_records_outcome;
use read_rules::metric_line;
use read_rules::slow_read_records_metric;
pub(super) use recording_rules::command_metric_enabled;
pub(super) use recording_rules::command_records_metric;
pub(crate) use recording_rules::output_measurement_opted_in;
pub(super) use row_fields::compact_row_fields;
pub(super) use row_fields::with_spans;

#[cfg(test)]
mod tests {
    fn engine_label(command: &str) -> Option<String> {
        engine_command_label(&command.split(' ').map(str::to_string).collect::<Vec<_>>())
    }

    #[test]
    fn the_repo_flag_is_read_in_both_spellings() {
        let spaced = ["explore", "--repo", "/a/b"].map(str::to_string);
        let joined = ["graph", "node", "--repo=/a/c"].map(str::to_string);
        assert_eq!(
            engine_command_repository(&spaced).unwrap().to_str(),
            Some("/a/b")
        );
        assert_eq!(
            engine_command_repository(&joined).unwrap().to_str(),
            Some("/a/c")
        );
        assert_eq!(
            engine_label("graph related --files a").as_deref(),
            Some("graph.related")
        );
    }

    #[test]
    fn engine_commands_get_labels_without_arguments() {
        assert_eq!(
            engine_label("explore --request secret-task").as_deref(),
            Some("explore")
        );
        assert_eq!(
            engine_label("graph callers /repo Secret").as_deref(),
            Some("graph.callers")
        );
        assert_eq!(
            engine_label("graph impact --repo /r").as_deref(),
            Some("graph.impact")
        );
        assert_eq!(
            engine_label("task scope --task x").as_deref(),
            Some("task.scope")
        );
        // A positional that is not a known subcommand word never reaches the label.
        assert_eq!(
            engine_label("query /private/path").as_deref(),
            Some("query")
        );
        assert_eq!(engine_label("status"), None);
    }

    #[test]
    fn an_engine_command_writes_a_row_with_its_spans_only_in_a_registered_repository() {
        let root = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            assert!(
                std::process::Command::new("git")
                    .args(args)
                    .current_dir(root.path())
                    .status()
                    .unwrap()
                    .success()
            );
        };
        git(&["init", "-q", "-b", "main"]);
        let args: Vec<String> = ["explore", "--request", "x", "--repo"]
            .into_iter()
            .map(str::to_string)
            .chain([root.path().to_str().unwrap().to_string()])
            .collect();
        let log = root.path().join(".aethyme/logs/command-metrics.jsonl");

        // Unenrolled: no `.aethyme` directory, so no trace is created.
        assert_eq!(measure_engine_command(&args, || 0), 0);
        assert!(!root.path().join(".aethyme").exists());

        std::fs::create_dir(root.path().join(".aethyme")).unwrap();
        // A committed `.aethyme` is not enrollment: the broker's identity
        // marker in the git directory, which a repository cannot ship, is.
        assert_eq!(measure_engine_command(&args, || 0), 0);
        assert!(!log.exists());
        crate::store::repository_identity::ensure_repository_uuid_marker(
            &root.path().join(".git"),
            None,
        )
        .unwrap();
        let code = measure_engine_command(&args, || {
            drop(aethyme_engine::phase_spans::span("explore_source_search"));
            3
        });
        assert_eq!(code, 3);
        let text = std::fs::read_to_string(&log).unwrap();
        let row: serde_json::Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
        assert_eq!(row["command"], "explore");
        assert_eq!(row["exit"], 3);
        assert_eq!(row["explore_mode"], "text_search");
        assert!(
            row["phase_counts"]["explore_source_search"] == 1
                || row["phase_timings_ms"]["explore_source_search"].is_u64(),
            "{row}"
        );
        assert!(!text.contains("secret"));
    }

    use super::{
        SLOW_READ_METRIC_FLOOR, command_metric_enabled, command_records_metric,
        command_records_outcome, engine_command_label, engine_command_repository,
        measure_engine_command, metric_line, safe_command_surface, slow_read_records_metric,
        with_spans,
    };

    #[test]
    fn command_metric_line_promotes_latency_and_preserves_legacy_fields() {
        let latency = serde_json::json!({
            "schema_version": 1,
            "elapsed_ms": 10,
            "exclusive_wall_ms": {"unknown": 10},
        });
        let line = super::command_metric_line(
            "status",
            10,
            crate::exit_status::SUCCESS,
            0,
            None,
            serde_json::json!({
                "schema_version": 1,
                "child_command_ms": 0,
                "queue_wait_ms": 0,
                "broker_and_unattributed_ms": 10,
                "retries": 0,
                "latency_attribution": latency,
            }),
            serde_json::Map::new(),
        );
        let row: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(row["command"], "status");
        assert_eq!(row["duration_ms"], 10);
        assert_eq!(row["exit"], crate::exit_status::SUCCESS);
        assert!(row["ts"].is_i64());
        assert!(row["aethyme_version"].is_string());
        assert_eq!(row["latency_attribution"]["elapsed_ms"], 10);
        assert_eq!(row["attribution"]["schema_version"], 1);
        assert!(row["attribution"].get("latency_attribution").is_none());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn knowledge_peak_memory_uses_byte_units() {
        assert!(super::knowledge::peak_rss().is_some_and(|bytes| bytes >= 1024 * 1024));
    }

    #[cfg(unix)]
    #[test]
    fn metric_lines_carry_the_process_cpu_time() {
        let cpu = super::process_cpu_ms().expect("getrusage works on unix");
        for field in ["user", "system", "children_user", "children_system"] {
            assert!(cpu[field].is_u64(), "{field}: {cpu}");
        }
    }

    #[test]
    fn caller_hints_keep_only_the_executable_name() {
        use super::sanitize_process_name;
        assert_eq!(sanitize_process_name("zsh\n").as_deref(), Some("zsh"));
        assert_eq!(
            sanitize_process_name("/usr/local/bin/node").as_deref(),
            Some("node")
        );
        assert_eq!(sanitize_process_name("-zsh").as_deref(), Some("zsh"));
        assert_eq!(
            sanitize_process_name("/opt/My Tools/poll er").as_deref(),
            Some("poller")
        );
        assert_eq!(sanitize_process_name("  \n"), None);
        assert_eq!(sanitize_process_name(&"x".repeat(200)).unwrap().len(), 64);
    }

    #[test]
    fn this_process_reports_a_bare_parent_name() {
        if let Some(name) = super::caller_hint() {
            assert!(!name.is_empty() && name.len() <= 64);
            assert!(!name.contains('/') && !name.contains(' '));
        }
    }

    #[test]
    fn every_metric_row_names_the_release_that_wrote_it() {
        let line = metric_line(
            7,
            "submit",
            1200,
            3,
            42,
            ",\"phase_counts\":{\"broker_open\":1}",
        );
        assert!(line.ends_with('\n'));
        let row: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(row["aethyme_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(row["ts"], 7);
        assert_eq!(row["command"], "submit");
        assert_eq!(row["duration_ms"], 1200);
        assert_eq!(row["exit"], 3);
        assert_eq!(row["output_bytes"], 42);
        assert_eq!(row["phase_counts"]["broker_open"], 1);

        let bare: serde_json::Value =
            serde_json::from_str(&metric_line(7, "status", 1, 0, 0, "")).unwrap();
        assert_eq!(bare["aethyme_version"], env!("CARGO_PKG_VERSION"));
    }

    /// Labels are built from the resolved internal spelling, which is what
    /// the dispatcher records.
    fn label(public: &str) -> Option<String> {
        let args = public
            .split_whitespace()
            .map(str::to_string)
            .collect::<Vec<_>>();
        safe_command_surface(&super::super::surface::resolve(&args).args)
    }

    #[test]
    fn the_three_ways_to_end_a_session_record_distinct_labels() {
        assert_eq!(label("finish --session 3").as_deref(), Some("finish"));
        assert_eq!(label("finish close --session 3").as_deref(), Some("close"));
        assert_eq!(label("finish cleanup 3").as_deref(), Some("cleanup"));
        // The pre-six-verb spelling is the same command, so the same label.
        assert_eq!(label("close --session 3").as_deref(), Some("close"));
    }

    #[test]
    fn resolved_public_and_advanced_verbs_have_command_labels() {
        use super::super::surface::{ADVANCED_VERBS, PUBLIC_VERBS, public_forms};
        for &(verb, _) in PUBLIC_VERBS {
            assert!(label(verb).is_some(), "{verb}");
        }
        for &(verb, _) in ADVANCED_VERBS {
            assert!(label(&format!("advanced {verb}")).is_some(), "{verb}");
        }
        for (verb, form) in public_forms() {
            assert!(label(&format!("{verb} {form}")).is_some(), "{verb} {form}");
        }
    }

    #[test]
    fn newly_labelled_inspections_and_polls_stay_quiet_by_default() {
        for invocation in [
            &["worktrees", "--measure"][..],
            &["watch", "pr", "list"],
            &["watch", "pr", "monitoring", "status"],
            &["watch", "pr", "service", "plan"],
            &["watch", "pr", "poll"],
            &["watch", "pr", "tick"],
            &["watch", "repo", "events"],
        ] {
            let args: Vec<_> = invocation.iter().map(|word| (*word).to_owned()).collect();
            assert!(safe_command_surface(&args).is_some(), "{invocation:?}");
            assert!(
                !command_metric_enabled(&args, false, false),
                "{invocation:?}"
            );
            assert!(command_metric_enabled(&args, true, false), "{invocation:?}");
            assert!(!command_records_outcome(&args), "{invocation:?}");
        }
    }

    #[test]
    fn only_a_slow_operations_read_records_its_row() {
        let args = |words: &[&str]| -> Vec<String> {
            words.iter().map(|word| (*word).to_owned()).collect()
        };
        let list = args(&["operations", "list", "--provider", "git"]);
        let slow = SLOW_READ_METRIC_FLOOR;
        assert!(slow_read_records_metric(&list, slow));
        assert!(!command_records_outcome(&list));
        assert_eq!(
            safe_command_surface(&list).as_deref(),
            Some("operations.list")
        );
        assert!(!slow_read_records_metric(&list, slow / 2));
        let snapshot = args(&["operations", "list", "--read-only-snapshot"]);
        assert!(!slow_read_records_metric(&snapshot, slow));
        assert!(!slow_read_records_metric(&args(&["insights"]), slow));
    }

    #[test]
    fn positional_values_never_reach_a_label() {
        assert_eq!(
            label("finish close --session 3 --json").as_deref(),
            Some("close")
        );
        assert_eq!(
            label("finish cleanup 42 --force").as_deref(),
            Some("cleanup")
        );
    }

    #[test]
    fn affected_gates_records_phase_metrics_without_a_broker_outcome_event() {
        let affected = ["gates", "affected", "--session", "7"]
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        assert!(command_records_metric(&affected));
        assert!(!command_records_outcome(&affected));

        let run = ["gates", "run", "--session", "7"]
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        assert!(command_records_outcome(&run));
    }

    /// The detached artifact worker leaves a timing line per run (its removal
    /// slices were otherwise invisible) but no broker outcome event, which
    /// would add a database row every minute.
    #[test]
    fn the_artifact_worker_records_phase_metrics_without_an_outcome_event() {
        let worker = ["gc", "__continue-artifacts", "/repository"].map(str::to_string);
        assert!(command_records_metric(&worker));
        assert!(!command_records_outcome(&worker));
        assert_eq!(
            safe_command_surface(&worker).as_deref(),
            Some("gc.__continue-artifacts")
        );
        let sweep = ["gc", "sweep", "--json"].map(str::to_string);
        assert_eq!(safe_command_surface(&sweep).as_deref(), Some("gc.sweep"));
    }

    /// The trash catch-up lane process writes its own row (labelled, no
    /// outcome event, like the worker), and so does `gc trash drain`.
    #[test]
    fn the_trash_catchup_lane_and_gc_trash_drain_write_metric_rows() {
        let lane = ["gc", "__trash-catchup", "/repository"].map(str::to_string);
        assert!(command_records_metric(&lane));
        assert!(!command_records_outcome(&lane));
        assert_eq!(
            safe_command_surface(&lane).as_deref(),
            Some("gc.__trash-catchup")
        );
        let drain = ["gc", "trash", "drain", "--json"].map(str::to_string);
        assert!(command_records_metric(&drain));
        assert_eq!(safe_command_surface(&drain).as_deref(), Some("gc.trash"));
        let other = ["gc", "trash", "list"].map(str::to_string);
        assert!(!command_records_metric(&other));
    }

    /// The checkout retirement lane process writes its own row (labelled,
    /// no outcome event, like the trash catch-up lane).
    #[test]
    fn the_checkout_retirement_lane_writes_a_metric_row() {
        let lane = ["gc", "__retire-lane", "/repository"].map(str::to_string);
        assert!(command_records_metric(&lane));
        assert!(!command_records_outcome(&lane));
        assert_eq!(
            safe_command_surface(&lane).as_deref(),
            Some("gc.__retire-lane")
        );
    }

    #[test]
    fn a_push_plan_is_an_observation_and_a_push_is_not() {
        let plan = ["push", "--session", "7", "--plan"].map(str::to_string);
        assert!(!command_records_metric(&plan));
        assert!(!command_records_outcome(&plan));
        let push = ["push", "--session", "7"].map(str::to_string);
        assert!(command_records_metric(&push));
    }

    #[test]
    fn compact_status_is_routine_and_full_status_is_recorded() {
        let compact = ["status", "--json"].map(str::to_string);
        assert!(!command_records_metric(&compact));
        assert!(!command_records_outcome(&compact));
        assert!(command_metric_enabled(&compact, false, false));
        let focused = ["status", "--session", "7", "--json"].map(str::to_string);
        assert!(command_metric_enabled(&focused, false, false));
        let full = ["status", "--full", "--json"].map(str::to_string);
        assert!(command_records_metric(&full));
    }

    #[test]
    fn exec_status_is_read_only_but_can_be_measured_when_opted_in() {
        let args = ["exec-status", "--session", "7"].map(str::to_string);
        assert_eq!(safe_command_surface(&args).as_deref(), Some("exec-status"));
        assert!(!command_records_metric(&args));
        assert!(!command_records_outcome(&args));
        assert!(command_metric_enabled(&args, true, false));
    }

    #[test]
    fn quick_test_does_not_write_invoking_repository_telemetry() {
        let quick_test = ["quick-test"].map(str::to_string);
        assert!(!command_records_metric(&quick_test));
        assert!(!command_records_outcome(&quick_test));
        assert!(!command_metric_enabled(&quick_test, true, true));
    }

    /// A whole-root reclaim plan ran for minutes and left no row at all: its
    /// label was unknown. It now records once it has run, and only then.
    #[test]
    fn a_reclaim_plan_records_its_metric_only_through_attached_details() {
        let plan = ["reclaim", "plan", "--json"].map(str::to_string);
        assert_eq!(label("gc reclaim plan").as_deref(), Some("reclaim.plan"));
        assert!(!command_records_metric(&plan));
        assert!(!command_records_outcome(&plan));
        assert!(
            !command_metric_enabled(&plan, false, false),
            "a refused selector attaches nothing and writes nothing"
        );
        assert!(command_metric_enabled(&plan, false, true));
    }

    /// Apply removes directories and used to leave neither a row nor an
    /// outcome event: `reclaim` was excluded wholesale with the plan.
    #[test]
    fn a_reclaim_apply_records_its_metric_and_outcome() {
        let digest = "a".repeat(64);
        let apply = ["reclaim", "apply", "--confirm", digest.as_str()].map(str::to_string);
        assert_eq!(
            label(&format!("gc reclaim apply --confirm {digest}")).as_deref(),
            Some("reclaim.apply")
        );
        assert!(command_records_metric(&apply));
        assert!(command_records_outcome(&apply));
        assert!(command_metric_enabled(&apply, false, false));
    }

    /// A command that attaches a malformed `phase_counts` must not make the
    /// spans vanish without a trace.
    #[test]
    fn spans_survive_a_non_object_phase_field() {
        let spans = crate::phase_telemetry::Recorder::default();
        {
            let _installed = crate::phase_telemetry::install(spans.clone());
            crate::phase_telemetry::add("subprocess_git", std::time::Duration::from_millis(2));
        }
        let attached = serde_json::json!({"phase_timings_ms": 7, "phase_counts": [1, 2]});

        let fields = with_spans(attached.as_object().unwrap().clone(), &spans);

        assert_eq!(fields["phase_counts"]["subprocess_git"], 1);
        assert_eq!(fields["phase_timings_ms"]["subprocess_git"], 2);
    }

    #[test]
    fn spans_never_replace_counts_or_phases_the_command_attached() {
        let spans = crate::phase_telemetry::Recorder::default();
        {
            let _installed = crate::phase_telemetry::install(spans.clone());
            crate::phase_telemetry::add("subprocess_git", std::time::Duration::from_millis(2));
            crate::phase_telemetry::add("measured", std::time::Duration::from_millis(9));
        }
        let attached = serde_json::json!({
            "phase_timings_ms": {"measured": 1},
            "phase_counts": {"measured": 40, "unmeasured": 3},
        });

        let fields = with_spans(attached.as_object().unwrap().clone(), &spans);

        assert_eq!(fields["phase_counts"]["measured"], 40);
        assert_eq!(fields["phase_counts"]["unmeasured"], 3);
        assert_eq!(fields["phase_counts"]["subprocess_git"], 1);
        assert_eq!(fields["phase_timings_ms"]["measured"], 1);
        assert_eq!(fields["phase_timings_ms"]["subprocess_git"], 2);
    }

    #[test]
    fn attached_facts_reach_the_metric_line_without_replacing_the_commands_own() {
        let spans = crate::phase_telemetry::Recorder::default();
        {
            let _installed = crate::phase_telemetry::install(spans.clone());
            crate::phase_telemetry::attach(
                "lifecycle_lock",
                serde_json::json!({"queue_position": 2, "outcome": "timeout"}),
            );
            crate::phase_telemetry::attach("owned", serde_json::json!("from a span"));
        }
        let attached = serde_json::json!({"owned": "by the command"});

        let fields = with_spans(attached.as_object().unwrap().clone(), &spans);

        assert_eq!(fields["lifecycle_lock"]["queue_position"], 2);
        assert_eq!(fields["lifecycle_lock"]["outcome"], "timeout");
        assert_eq!(fields["owned"], "by the command");
    }

    #[test]
    fn opted_in_measurement_does_not_make_gc_plan_rewrite_its_own_input() {
        let gc_plan = ["gc", "plan"].map(str::to_string);
        assert!(!command_metric_enabled(&gc_plan, true, false));
        assert!(!command_metric_enabled(&gc_plan, true, true));

        let status = ["status"].map(str::to_string);
        assert!(command_metric_enabled(&status, true, false));

        let gc_apply = ["gc", "apply"].map(str::to_string);
        assert!(command_metric_enabled(&gc_apply, false, false));
    }

    /// Real row shapes (an `exec`, a `status`, a `prepare` and a `gc`; paths,
    /// ids and hashes replaced by placeholders), as written before compaction.
    const REPRESENTATIVE_ROWS: &str = include_str!("telemetry_fixtures/representative_rows.jsonl");

    fn effective(
        row: &serde_json::Map<String, serde_json::Value>,
    ) -> std::collections::BTreeMap<String, (u64, u64)> {
        let get = |field: &str| {
            row.get(field)
                .and_then(|value| value.as_object())
                .cloned()
                .unwrap_or_default()
        };
        let (timings, counts) = (get("phase_timings_ms"), get("phase_counts"));
        let mut names: std::collections::BTreeSet<&String> = timings.keys().collect();
        names.extend(counts.keys());
        names
            .into_iter()
            .map(|name| {
                let ms = timings.get(name).and_then(|v| v.as_u64()).unwrap_or(0);
                // Absent count: 1 when the name has a timing, else 0.
                let count = counts
                    .get(name)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(u64::from(timings.contains_key(name)));
                (name.clone(), (ms, count))
            })
            .filter(|(_, (ms, count))| *ms != 0 || *count != 0)
            .collect()
    }

    #[test]
    fn compaction_keeps_every_phase_fact_and_shrinks_representative_rows() {
        let (mut before_total, mut after_total) = (0usize, 0usize);
        for line in REPRESENTATIVE_ROWS.lines() {
            let original: serde_json::Map<String, serde_json::Value> =
                serde_json::from_str(line).unwrap();
            let mut compacted = original.clone();
            super::compact_row_fields(&mut compacted);

            // Same timings and counts once absent is read as 0 (or 1 beside a timing).
            assert_eq!(effective(&compacted), effective(&original), "{line}");
            // Nothing a reader branches on moved.
            for field in ["ts", "command", "duration_ms", "exit", "outcome", "cpu_ms"] {
                assert_eq!(compacted.get(field), original.get(field), "{field}");
            }
            let json = serde_json::Value::Object(compacted.clone());
            assert!(!json.to_string().contains("null"), "{json}");
            assert!(!json.to_string().contains("{}") && !json.to_string().contains("[]"));

            let before = line.len();
            let after = serde_json::to_string(&compacted).unwrap().len();
            assert!(after * 100 <= before * 90, "{before} -> {after}: {line}");
            before_total += before;
            after_total += after;
        }
        eprintln!("representative rows: {before_total} -> {after_total} bytes");
        // Measured at 38438 -> about 26900: the entries that only said
        // "zero" or "once" are gone, and counters that ran once without a
        // measurable time stay as the only record that they ran.
        assert!(
            after_total * 100 <= before_total * 75,
            "{before_total} -> {after_total}"
        );
    }

    #[test]
    fn compaction_drops_zero_and_implied_entries_only() {
        let mut fields = serde_json::json!({
            "session_id": null,
            "empty": {},
            "list": [],
            "nested": {"keep": 0, "gone": null, "also_gone": {}},
            "phase_timings_ms": {"timed_once": 7, "timed_twice": 9, "zero_once": 0, "zero_never": 0},
            "phase_counts": {"timed_once": 1, "timed_twice": 2, "zero_once": 1, "zero_never": 0, "plain": 3},
        })
        .as_object()
        .unwrap()
        .clone();
        super::compact_row_fields(&mut fields);
        assert_eq!(
            serde_json::Value::Object(fields),
            serde_json::json!({
                "nested": {"keep": 0},
                "phase_timings_ms": {"timed_once": 7, "timed_twice": 9},
                "phase_counts": {"timed_twice": 2, "zero_once": 1, "plain": 3},
            })
        );
    }
}
