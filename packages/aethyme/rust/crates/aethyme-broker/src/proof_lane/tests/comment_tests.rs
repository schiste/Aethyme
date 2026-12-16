use serde_json::json;

use super::{NOON_MS, row};
use crate::proof_lane::admission;
use crate::proof_lane::comment::{COMMENT_MARKER, render};
use crate::proof_lane::comment_upsert::{Upsert, choose, gh_call};
use crate::proof_lane::config::ProofConfig;
use crate::proof_lane::ledger::ProofOutcome;
use crate::proof_lane::stats::stats;

#[test]
fn the_comment_renders_the_ledger_budget_and_kill_state() {
    let mut refuted = row("g", "d2", ProofOutcome::Refuted, NOON_MS);
    refuted.replayed = true;
    refuted.assumptions = vec!["a".into(), "b|c".into()];
    // The older row for the same symbol and bytes is superseded.
    let older = row("g", "d2", ProofOutcome::Unknown, NOON_MS - 1);
    let rows = vec![
        row("f", "d1", ProofOutcome::Proved, NOON_MS),
        older,
        refuted,
    ];
    let config = ProofConfig::default();
    let usage = admission::usage(&rows, NOON_MS, Some(7), None);
    let verdict = stats(&rows, &config.kill, config.kill.window_days, NOON_MS);
    let text = render(Some("abcdef0123456789"), &rows, &usage, &config, &verdict);
    assert_eq!(
        text,
        "<!-- aethyme:proof-lane -->\n### Aethyme proof lane\n\nHead `abcdef012345`\n\n\
| Lane | Symbol | Outcome | Assumptions | Tokens | Replayed |\n|---|---|---|---|---|---|\n\
| breeze | `f` | proved | 0 | 1500 | no |\n| breeze | `g` | refuted | 2 | 1500 | yes |\n\n\
Budget today: 3 of 10 runs, 4500 of 6000000 tokens.\n\
Kill criteria (14 day window): InsufficientData (3 judged run(s) in the window; a verdict needs 10)\n"
    );
    let empty = render(None, &[], &Default::default(), &config, &verdict);
    assert!(empty.starts_with(COMMENT_MARKER));
    assert!(empty.contains("No proof attempts recorded"));
}

fn comment(body: &str, id: u64) -> serde_json::Value {
    json!({"body": body, "url": format!("https://github.com/o/r/pull/1#issuecomment-{id}")})
}

#[test]
fn upsert_edits_the_marked_comment_and_creates_when_none_exists() {
    let body = format!("{COMMENT_MARKER}\nnew");
    let other = comment("looks good", 1);
    assert_eq!(
        choose(std::slice::from_ref(&other), &body),
        Ok(Upsert::Create)
    );
    assert_eq!(choose(&[], &body), Ok(Upsert::Create));
    let ours = comment(&format!("{COMMENT_MARKER}\nold"), 22);
    let later = comment(&format!("{COMMENT_MARKER}\nduplicate"), 33);
    assert_eq!(
        choose(&[other.clone(), ours, later], &body),
        Ok(Upsert::Update(22)),
        "the first marked comment is the one edited"
    );
    let same = comment(&format!("{body}\n"), 44);
    assert_eq!(choose(&[same], &body), Ok(Upsert::Unchanged(44)));
    // A marked comment whose REST id cannot be read is an error, not a duplicate.
    let broken = json!({"body": body, "url": "https://example.invalid/x"});
    assert!(choose(&[broken], &body).is_err());
}

#[test]
fn the_write_arguments_follow_the_upsert_and_unchanged_writes_nothing() {
    let (create, reason) = gh_call(&Upsert::Create, "b".into(), 9, "o/r").unwrap();
    assert_eq!(create[..3], ["pr", "comment", "9"]);
    assert!(reason.contains("#9"));
    let (update, _) = gh_call(&Upsert::Update(22), "b".into(), 9, "o/r").unwrap();
    assert_eq!(
        update[..4],
        ["api", "-X", "PATCH", "repos/o/r/issues/comments/22"]
    );
    assert!(gh_call(&Upsert::Unchanged(22), "b".into(), 9, "o/r").is_none());
}
