use std::time::{Duration, Instant};

use super::adapter_tests::{OK_RESULT, alive, run_script};
use super::{NOON_MS, row};
use crate::proof_lane::admission;
use crate::proof_lane::ledger::{ProofOutcome, TokenUsage};
use crate::proof_lane::progress::{PROGRESS_MAX_BYTES, read_tokens};

/// Bash that rewrites `progress.json` atomically with `$1`.
const WRITE_PROGRESS: &str = "progress() { printf '{\"tokens_used\": %s}' \"$1\" >\"$out/p.tmp\" && mv \"$out/p.tmp\" \"$out/progress.json\"; }\nmkdir -p \"$out\"";

#[test]
fn an_adapter_whose_progress_passes_the_cap_is_killed_and_charged() {
    let body = format!(
        "{WRITE_PROGRESS}\necho $$ >\"$out/pid\"\nfor n in 100 600 1500 4000; do progress $n; sleep 0.5; done\nsleep 30"
    );
    let started = Instant::now();
    let (run, dir) = run_script(&body, 1_000, Duration::from_secs(30));
    assert!(started.elapsed() < Duration::from_secs(15));
    assert_eq!(run.outcome, ProofOutcome::BudgetExceeded);
    assert!(run.tokens.total() >= 1_500, "{:?}", run.tokens);
    assert!(!run.tokens_estimated);
    assert!(run.reason.as_deref().unwrap().contains("cap"));
    let pid: i32 = std::fs::read_to_string(dir.path().join("out/pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(!alive(pid), "the adapter's process group must be gone");
}

#[test]
fn a_decisive_result_is_charged_the_higher_of_progress_and_result_tokens() {
    let result = OK_RESULT.replace(
        "\"tokens\":{\"input\":0,\"output\":0}",
        "\"tokens\":{\"input\":100,\"output\":20}",
    );
    let body =
        format!("{WRITE_PROGRESS}\nprogress 900\nprintf '%s' '{result}' >\"$out/result.json\"");
    let (run, _dir) = run_script(&body, 1_000, Duration::from_secs(10));
    assert_eq!(run.outcome, ProofOutcome::Proved);
    assert_eq!(run.tokens.total(), 900);
    // The result reporting more than the progress file keeps the result.
    let body =
        format!("{WRITE_PROGRESS}\nprogress 10\nprintf '%s' '{result}' >\"$out/result.json\"");
    let (run, _dir) = run_script(&body, 1_000, Duration::from_secs(10));
    assert_eq!((run.tokens.input, run.tokens.output), (100, 20));
}

#[test]
fn a_malformed_progress_file_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let write = |text: &[u8]| std::fs::write(dir.path().join("progress.json"), text).unwrap();
    assert_eq!(read_tokens(dir.path()), None, "missing");
    write(br#"{"tokens_used": 42}"#);
    assert_eq!(read_tokens(dir.path()), Some(42));
    write(b"not json");
    assert_eq!(read_tokens(dir.path()), None);
    write(br#"{"tokens_used": -5}"#);
    assert_eq!(read_tokens(dir.path()), None);
    write(br#"{"tokens_used": "9999999999"}"#);
    assert_eq!(read_tokens(dir.path()), None);
    write(br#"{"other": 1}"#);
    assert_eq!(read_tokens(dir.path()), None);
    let mut big = br#"{"tokens_used": 9999999, "pad": ""#.to_vec();
    big.resize(PROGRESS_MAX_BYTES as usize + 10, b'x');
    big.extend_from_slice(b"\"}");
    write(&big);
    assert_eq!(read_tokens(dir.path()), None, "past the 4 KiB bound");
}

#[test]
fn garbage_progress_never_kills_a_run() {
    let result = OK_RESULT;
    let body = format!(
        "mkdir -p \"$out\"; printf 'garbage{{{{' >\"$out/progress.json\"\nsleep 2.5\nprintf '%s' '{result}' >\"$out/result.json\""
    );
    let (run, _dir) = run_script(&body, 1_000, Duration::from_secs(20));
    assert_eq!(run.outcome, ProofOutcome::Proved);
    assert_eq!(run.tokens.total(), 0);
}

#[test]
fn an_unavailable_adapter_spends_nothing_and_budget_exceeded_is_the_brokers_alone() {
    let unavailable = OK_RESULT.replace("\"proved\"", "\"adapter_unavailable\"");
    let body = format!("printf '%s' '{unavailable}' >\"$out/result.json\"");
    let (run, _dir) = run_script(&body, 1_000, Duration::from_secs(10));
    assert_eq!(run.outcome, ProofOutcome::AdapterUnavailable);
    assert_eq!((run.tokens.total(), run.tokens_estimated), (0, false));
    let exceeded = OK_RESULT.replace("\"proved\"", "\"budget_exceeded\"");
    let body = format!("printf '%s' '{exceeded}' >\"$out/result.json\"");
    let (run, _dir) = run_script(&body, 1_000, Duration::from_secs(10));
    assert_eq!(run.outcome, ProofOutcome::Error);
    assert!(
        run.reason
            .as_deref()
            .unwrap()
            .contains("reserved for the broker")
    );
}

#[test]
fn an_adapter_that_spends_tokens_then_reports_unavailable_is_a_charged_run() {
    let unavailable = OK_RESULT.replace("\"proved\"", "\"adapter_unavailable\"");
    // Progress shows 50k, the result says nothing.
    let body = format!(
        "{WRITE_PROGRESS}\nprogress 50000\nprintf '%s' '{unavailable}' >\"$out/result.json\""
    );
    let (run, _dir) = run_script(&body, 400_000, Duration::from_secs(10));
    assert_eq!(run.outcome, ProofOutcome::Error);
    assert_eq!(run.tokens.total(), 50_000);
    // The result reports the 50k itself.
    let spent = unavailable.replace(
        "\"tokens\":{\"input\":0,\"output\":0}",
        "\"tokens\":{\"input\":40000,\"output\":10000}",
    );
    let body = format!("printf '%s' '{spent}' >\"$out/result.json\"");
    let (run, _dir) = run_script(&body, 400_000, Duration::from_secs(10));
    assert_eq!(
        (run.outcome, run.tokens.total()),
        (ProofOutcome::Error, 50_000)
    );
}

#[test]
fn a_row_that_spent_tokens_counts_toward_both_budgets_whatever_its_outcome() {
    let mut spent = row("f", "d1", ProofOutcome::AdapterUnavailable, NOON_MS);
    spent.tokens = TokenUsage {
        input: 50_000,
        output: 0,
    };
    let mut free = row("g", "d2", ProofOutcome::AdapterUnavailable, NOON_MS);
    free.tokens = TokenUsage::default();
    let usage = admission::usage(&[spent, free], NOON_MS, None, None);
    assert_eq!((usage.runs_today, usage.tokens_today), (1, 50_000));
}
