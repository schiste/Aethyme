//! What reading costs with 64 and with 512 records. The times are printed, not
//! asserted: `.config/nextest.toml` shows this suite's output in CI.
use crate::knowledge_delivery_fixture::{Fixture, HEADER, git};
use serde_json::{Value, json};
use std::time::Instant;

const GRANT: [(&str, &str); 2] = [("AETHYME_KNOWLEDGE_K6", "1"), ("AETHYME_KNOWLEDGE_K2", "1")];
const READ: [(&str, &str); 2] = [("AETHYME_KNOWLEDGE_K6", "1"), ("AETHYME_KNOWLEDGE_K4", "1")];

/// Publish from the session until the catalogue holds `records`, keeping the
/// IDs of the earlier round, and commit it.
pub(crate) fn grow(fixture: &Fixture, records: usize) {
    let file = fixture.worktree.join(".aethyme/knowledge/selection.json");
    let mut selection: Value = std::fs::read(&file).map_or_else(
        |_| json!({"domain":"bulk","documents":[]}),
        |bytes| serde_json::from_slice(&bytes).unwrap(),
    );
    let documents = selection["documents"].as_array_mut().unwrap();
    // The fixture already publishes three records.
    for line in documents.len() + 1..=records - 3 {
        documents.push(
            json!({"slug":format!("replica-{line}"),"title":"Replica ledger",
            "language":"en","path":"docs/bulk.md","first":line,"last":line}),
        );
    }
    std::fs::write(&file, selection.to_string()).unwrap();
    let publish = |args: &[&str]| -> Value {
        let base = ["knowledge", "publish", "--allow-write", "--json"];
        let out = fixture.run(&fixture.worktree, &[&base[..], args].concat(), &GRANT, "");
        serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{out:?}"))
    };
    let started = Instant::now();
    let preview = publish(&[]);
    let digest = preview["result"]["digest"].as_str();
    let digest = digest.unwrap_or_else(|| panic!("{preview}"));
    let applied = publish(&["--confirm", digest]);
    assert_eq!(applied["result"]["preview"], false, "{applied}");
    let ms = started.elapsed().as_millis();
    println!("knowledge scale: records={records} publish_preview_and_confirm_ms={ms}");
    git(&fixture.worktree, &["add", "-f", ".aethyme/knowledge"]);
    git(&fixture.worktree, &["commit", "-qm", "bulk"]);
}

#[test]
fn a_brief_and_a_governed_file_lookup_with_64_and_512_records() {
    let fixture = Fixture::new(true);
    let note: String = (1..=509)
        .map(|line| format!("Replica {line} keeps shard ledger {line}.\n"))
        .collect();
    std::fs::write(fixture.worktree.join("docs/bulk.md"), note).unwrap();
    git(&fixture.worktree, &["add", "docs/bulk.md"]);
    git(&fixture.worktree, &["commit", "-qm", "bulk note"]);
    for records in [64, 512] {
        grow(&fixture, records);
        let (mut briefs, mut lookups) = (Vec::new(), Vec::new());
        // What the first lookup of a new revision gave.
        let mut first = None;
        for sample in 0..5 {
            // A new conversation each time, so the record is delivered again.
            let event = json!({"session_id":format!("scale-{records}-{sample}"),
                "tool_name":"Edit",
                "tool_input":{"file_path":fixture.worktree.join("src/lease.rs")}});
            let started = Instant::now();
            let repo = fixture.worktree.to_str().unwrap();
            let hook = ["hook", "PreToolUse", "--repo", repo];
            let measure = [
                ("AETHYME_KNOWLEDGE_M0", "1"),
                ("AETHYME_MEASURE_OUTPUT", "1"),
            ];
            let out = fixture.run(&fixture.worktree, &hook, &measure, &event.to_string());
            lookups.push(started.elapsed().as_millis());
            let told = String::from_utf8(out.stdout).unwrap();
            assert!(told.contains(HEADER), "{told}");
            // The first lookup checks every record. Reusing that answer changes
            // no byte of what is given.
            assert_eq!(&told, first.get_or_insert_with(|| told.clone()));
            // The guard against growth, whatever the machine: only the first
            // read of a revision checks each record.
            let log = fixture.repo.join(".aethyme/logs/command-metrics.jsonl");
            let rows = std::fs::read_to_string(log).unwrap();
            let row: Value = serde_json::from_str(rows.lines().last().unwrap()).unwrap();
            let phases = &row["knowledge_phase_us"];
            let skipped = sample > 0;
            assert_eq!(
                phases["knowledge_parse_verified"].is_u64(),
                skipped,
                "{row}"
            );
            assert_eq!(phases["knowledge_parse"].is_null(), skipped, "{row}");
            let args = ["knowledge", "brief", "mirror quota uploads"];
            let started = Instant::now();
            let out = fixture.run(&fixture.worktree, &args, &READ, "");
            briefs.push(started.elapsed().as_millis());
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(text.contains("Mirror quota"), "{text}");
        }
        briefs.sort_unstable();
        lookups.sort_unstable();
        println!(
            "knowledge scale: records={records} brief_median_ms={} governed_lookup_median_ms={}",
            briefs[2], lookups[2]
        );
    }
}
