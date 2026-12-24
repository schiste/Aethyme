//! Usage text, the CLI observer and the measurements a host can read back.
use super::*;
use crate::knowledge_service::test_support::*;
use std::path::PathBuf;

fn name(test: &str) -> String {
    format!("{}::{test}", module_path!())
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn every_changing_command_explains_itself_without_running() {
    for (operation, start) in [
        ("coverage", "Usage: aethyme knowledge coverage"),
        ("publish", "Usage: aethyme knowledge publish"),
        ("enroll", "Usage: aethyme knowledge enroll"),
        ("curate", "Usage: aethyme knowledge curate"),
        ("mint-id", "Usage: aethyme knowledge mint-id"),
        ("ask", "Usage: aethyme knowledge ask"),
        ("approve", "Usage: aethyme knowledge approve|reject"),
        ("reject", "Usage: aethyme knowledge approve|reject"),
        ("apply", "Usage: aethyme knowledge apply"),
        ("editorial", "Usage: aethyme knowledge editorial"),
    ] {
        for flag in ["--help", "-h"] {
            let usage = help::usage(&args(&[operation, "x", flag])).unwrap();
            assert!(usage.starts_with(start), "{operation}: {usage}");
        }
        assert_eq!(help::usage(&args(&[operation, "x"])), None, "{operation}");
    }
    assert_eq!(help::usage(&args(&["search", "--help"])), None);
    assert_eq!(help::usage(&args(&["--help"])), None);
}

struct Last(Vec<(u8, usize, Option<Value>)>);

impl Observer for Last {
    fn begin(&mut self) {}
    fn finish(&mut self, exit: u8, bytes: usize, sample: Option<Value>) {
        self.0.push((exit, bytes, sample));
    }
}

#[test]
fn a_sample_holds_counters_and_fixed_words_only() {
    // Outside an observed command nothing is kept.
    meter::capture("brief", &json!({"status":"ok"}));
    let mut seen = Last(Vec::new());
    let main = Path::new("/registered");
    assert_eq!(meter::main_root(Path::new("/here")), Path::new("/here"));
    assert_eq!(meter::observed(&args(&["nonsense"]), main, &mut seen), 2);
    assert_eq!(seen.0, [(2, 0, None)]);

    struct Capturing(Vec<Value>);
    impl Observer for Capturing {
        fn begin(&mut self) {
            assert_eq!(
                meter::main_root(Path::new("/here")),
                Path::new("/registered")
            );
            meter::capture(
                "brief",
                &json!({"status":"partial","next_cursor":1,"result":{
                    "omitted":4,"trust_policy":{"degraded":true},
                    "citations":[{"path":"secret.md","excerpt":"private"}]}}),
            );
        }
        fn finish(&mut self, _: u8, _: usize, sample: Option<Value>) {
            self.0.extend(sample);
        }
    }
    let mut seen = Capturing(Vec::new());
    meter::observed(&args(&["nonsense"]), main, &mut seen);
    let sample = &seen.0[0];
    assert_eq!(sample["operation"], "brief");
    assert_eq!(sample["status"], "partial");
    assert_eq!(
        (&sample["citations"], &sample["omitted"]),
        (&json!(1), &json!(4))
    );
    assert_eq!(sample["projection"]["excerpt_bytes"], 7);
    assert_eq!(sample["navigation_only"], true);
    assert_eq!(sample["more_pages"], true);
    assert!(!sample.to_string().contains("secret"));

    struct Unknown(Vec<Value>);
    impl Observer for Unknown {
        fn begin(&mut self) {
            meter::capture("/etc/passwd", &json!({"status":"my secret"}));
        }
        fn finish(&mut self, _: u8, _: usize, sample: Option<Value>) {
            self.0.extend(sample);
        }
    }
    let mut seen = Unknown(Vec::new());
    meter::observed(&args(&["nonsense"]), main, &mut seen);
    assert_eq!(
        seen.0,
        [json!({"schema_version":1,"operation":"invalid","status":"unknown"})]
    );
    assert_eq!(meter::main_root(Path::new("/here")), Path::new("/here"));
}

#[test]
fn ranking_counters_are_kept_only_while_measurement_is_on() {
    let mut env = ALL.to_vec();
    env.push(("AETHYME_KNOWLEDGE_M0", "1"));
    if !isolated(
        &name("ranking_counters_are_kept_only_while_measurement_is_on"),
        &env,
    ) {
        return;
    }
    let rows = [json!({"basis":"relation"}), json!({"basis":"text"})];
    evidence::ranked(9, 4, 2, true, &rows, 1, 3);
    assert_eq!(
        evidence::take(),
        Some(json!({"visible":9,"text_matches":4,"linked_candidates":2,
            "traversal_truncated":true,"ranked":2,"rank_byte_drops":1,
            "rank_limit_drops":3,"relation_results":1}))
    );
    assert_eq!(evidence::take(), None);
}

#[test]
fn telemetry_reads_the_log_and_an_explicitly_named_quality_report() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let report = base.join(".aethyme/logs/reading-quality.json");
    let report_name = report.to_str().unwrap().to_owned();
    let mut env = ALL.to_vec();
    env.push(("AETHYME_KNOWLEDGE_M1_REPORT", &report_name));
    env.push(("TELEMETRY_ROOT", base.to_str().unwrap()));
    if !isolated(
        &name("telemetry_reads_the_log_and_an_explicitly_named_quality_report"),
        &env,
    ) {
        return;
    }
    let root = PathBuf::from(std::env::var_os("TELEMETRY_ROOT").unwrap());
    let report = root.join(".aethyme/logs/reading-quality.json");
    let monitor = |operation: &str| {
        let request = json!({"schema_version":1,"operation":operation,"revision":"initial"});
        handle(&root, &request.to_string(), false)
    };
    let health = monitor("health");
    assert_eq!(health["status"], "partial");
    assert_eq!(health["result"]["reasons"], json!(["empty_public_view"]));

    let absent = monitor("telemetry");
    assert_eq!(absent["status"], "partial", "{absent}");
    assert_eq!(absent["result"]["log_status"], "unavailable");
    assert_eq!(
        absent["result"]["offline_quality"],
        json!({"status":"unavailable"})
    );

    // A long log is read from its tail, at most 128 whole rows.
    write(&root, ".aethyme/logs/command-metrics.jsonl", &{
        let row = json!({"command":"status","padding":"x".repeat(2000)});
        format!("{row}\n").repeat(200)
    });
    let metric = |k: &str| json!({"n":40,"unknown":0,"baseline":0.5,"candidate":0.75,"delta":0.25,"ci95":[0.1,0.3],"label":k});
    let mut metrics = json!({});
    for key in [
        "precision",
        "recall",
        "candidate_recall",
        "ndcg",
        "grounded_answer",
        "unsafe",
    ] {
        metrics[key] = metric(key);
    }
    let data = json!({"schema_version":"aethyme-retrieval-monitor-v1","split":"heldout","k":5,"metrics":metrics,"note":"private"});
    std::fs::write(&report, data.to_string()).unwrap();
    let observed = monitor("telemetry");
    assert_eq!(observed["result"]["log_status"], "observed");
    let samples = observed["result"]["candidate"]["unknown"].as_u64().unwrap();
    assert_eq!(samples, 64);
    let quality = &observed["result"]["offline_quality"];
    assert_eq!(quality["status"], "observed");
    assert_eq!(quality["precision"]["ci95"], json!([0.1, 0.3]));
    assert_eq!(quality["publication_authorized"], false);
    assert!(!observed.to_string().contains("private"));

    // A report that belongs to another root is not this root's.
    let elsewhere = root.join("nested");
    std::fs::create_dir(&elsewhere).unwrap();
    let request = json!({"schema_version":1,"operation":"telemetry","revision":"initial"});
    let other = handle(&elsewhere, &request.to_string(), false);
    assert!(other["result"]["offline_quality"].is_null(), "{other}");

    for broken in [" ".repeat(16385), "[".to_owned(), "{}".to_owned()] {
        std::fs::write(&report, broken).unwrap();
        let reply = monitor("telemetry");
        assert_eq!(reply["result"]["offline_quality"]["status"], "unavailable");
    }
    std::fs::write(root.join("real.json"), data.to_string()).unwrap();
    std::fs::remove_file(&report).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("real.json"), &report).unwrap();
        assert_eq!(
            monitor("telemetry")["result"]["offline_quality"]["status"],
            "unavailable"
        );
    }
}
