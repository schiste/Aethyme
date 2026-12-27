//! Where a read's time goes with 64, 256 and 512 records. Run by hand or by a
//! measuring job, in a release build: `cargo test --release -p aethyme-cli
//! --test it knowledge_phases -- --ignored --nocapture`. It prints fixed phase
//! names and numbers only.
use crate::knowledge_delivery_fixture::{Fixture, HEADER, git};
use crate::knowledge_scale_cli::grow;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Instant;

/// Microseconds by (operation, phase, records).
type Samples = BTreeMap<(&'static str, String, usize), Vec<u64>>;

const ROUNDS: usize = 30;

fn catalogue(records: usize) -> Fixture {
    let fixture = Fixture::new(true);
    let note: String = (1..=509)
        .map(|line| format!("Replica {line} keeps shard ledger {line}.\n"))
        .collect();
    std::fs::write(fixture.worktree.join("docs/bulk.md"), note).unwrap();
    git(&fixture.worktree, &["add", "docs/bulk.md"]);
    git(&fixture.worktree, &["commit", "-qm", "bulk note"]);
    grow(&fixture, records);
    fixture
}

/// Run one command, keep its wall time and what its metric row says.
fn measured(
    at: (&Fixture, usize, &'static str),
    args: &[&str],
    input: &Value,
    samples: &mut Samples,
) -> String {
    let (fixture, records, operation) = at;
    let envs = [
        ("AETHYME_KNOWLEDGE_K6", "1"),
        ("AETHYME_KNOWLEDGE_K4", "1"),
        ("AETHYME_KNOWLEDGE_M0", "1"),
        ("AETHYME_MEASURE_OUTPUT", "1"),
    ];
    let started = Instant::now();
    let out = fixture.run(&fixture.worktree, args, &envs, &input.to_string());
    let wall = started.elapsed().as_micros() as u64;
    assert!(out.status.success(), "{out:?}");
    let log = fixture.repo.join(".aethyme/logs/command-metrics.jsonl");
    let rows = std::fs::read_to_string(log).unwrap();
    let row: Value = serde_json::from_str(rows.lines().last().unwrap()).unwrap();
    let mut keep = |phase: &str, micros: u64| {
        let key = (operation, phase.to_owned(), records);
        samples.entry(key).or_default().push(micros);
    };
    keep("wall", wall);
    keep(
        "row",
        row["duration_ms"].as_u64().unwrap_or_default() * 1000,
    );
    for (name, micros) in row["knowledge_phase_us"].as_object().into_iter().flatten() {
        keep(name, micros.as_u64().unwrap_or_default());
    }
    String::from_utf8(out.stdout).unwrap()
}

/// A brief, a first touch, a prompt with nothing new and one that withdraws.
fn round(fixture: &Fixture, records: usize, sample: usize, samples: &mut Samples) {
    let conversation = format!("phases-{records}-{sample}");
    let brief = ["knowledge", "brief", "mirror quota uploads"];
    let text = measured((fixture, records, "brief"), &brief, &Value::Null, samples);
    assert!(text.contains("Mirror quota"), "{text}");
    let repo = fixture.worktree.to_str().unwrap();
    let edit = json!({"session_id":conversation,"tool_name":"Edit",
        "tool_input":{"file_path":fixture.worktree.join("src/lease.rs")}});
    let args = ["hook", "PreToolUse", "--repo", repo];
    let told = measured((fixture, records, "touch"), &args, &edit, samples);
    assert!(told.contains(HEADER), "{told}");
    let prompt = json!({"session_id":conversation,"prompt":"carry on"});
    let args = ["hook", "UserPromptSubmit", "--repo", repo];
    measured((fixture, records, "prompt_same"), &args, &prompt, samples);
    let source = fixture.worktree.join("docs/leases.md");
    let original = std::fs::read(&source).unwrap();
    std::fs::write(&source, "A lease conflict stops the peer.\n").unwrap();
    let told = measured(
        (fixture, records, "prompt_changed"),
        &args,
        &prompt,
        samples,
    );
    assert!(!told.trim().is_empty(), "nothing withdrawn");
    std::fs::write(&source, original).unwrap();
}

#[test]
#[ignore = "a measurement, for a release build"]
fn where_the_time_goes_at_64_256_and_512_records() {
    let sizes = [64, 256, 512].map(|records| (records, catalogue(records)));
    let mut samples = Samples::new();
    for sample in 0..ROUNDS {
        for (records, fixture) in &sizes {
            round(fixture, *records, sample, &mut samples);
        }
    }
    for ((operation, phase, records), mut micros) in samples {
        micros.sort_unstable();
        let n = micros.len();
        let (median, p95) = (micros[n / 2], micros[(n * 95).div_ceil(100) - 1]);
        println!(
            "phase op={operation} name={phase} records={records} n={n} median_us={median} p95_us={p95}"
        );
    }
}
