use super::{NOON_MS, row};
use crate::proof_lane::config::ProofKillCriteria;
use crate::proof_lane::ledger::{LedgerRow, ProofOutcome};
use crate::proof_lane::stats::{KillVerdict, stats};

fn rows(proved: usize, bugs: usize) -> Vec<LedgerRow> {
    let mut rows: Vec<LedgerRow> = (0..proved)
        .map(|index| row(&format!("p{index}"), "d", ProofOutcome::Proved, NOON_MS))
        .collect();
    for index in 0..bugs {
        let mut bug = row(&format!("b{index}"), "d", ProofOutcome::Refuted, NOON_MS);
        bug.replayed = true;
        rows.push(bug);
    }
    let mut refused = row("s", "d", ProofOutcome::SkippedBudget, NOON_MS);
    refused.budget = Some("max_runs_per_day".into());
    rows.push(refused);
    rows
}

#[test]
fn verdicts_follow_the_kill_criteria() {
    let kill = ProofKillCriteria::default();
    let few = stats(&rows(5, 0), &kill, 14, NOON_MS);
    assert_eq!(few.verdict, KillVerdict::InsufficientData);
    assert_eq!(few.targets, 5);
    assert_eq!(few.budget_refusals["max_runs_per_day"], 1);
    let no_bugs = stats(&rows(12, 0), &kill, 14, NOON_MS);
    assert_eq!(no_bugs.verdict, KillVerdict::Disable);
    let paying = stats(&rows(11, 1), &kill, 14, NOON_MS);
    assert_eq!(paying.verdict, KillVerdict::Continue);
    assert_eq!(paying.confirmed_bugs, 1);
    assert_eq!(paying.tokens_per_confirmed_bug, Some(12 * 1_500));
    assert_eq!(
        (paying.tokens_in, paying.tokens_out, paying.compiles),
        (12_000, 6_000, 12)
    );
    let costly = ProofKillCriteria {
        max_tokens_per_confirmed_bug: 10_000,
        ..kill
    };
    assert_eq!(
        stats(&rows(11, 1), &costly, 14, NOON_MS).verdict,
        KillVerdict::Disable
    );
}

#[test]
fn rows_outside_the_window_are_ignored() {
    let mut old = rows(20, 0);
    for row in &mut old {
        row.ts = crate::audit::format_utc_ms(NOON_MS - 15 * 86_400_000);
    }
    let report = stats(&old, &ProofKillCriteria::default(), 14, NOON_MS);
    assert_eq!(report.targets, 0);
    assert_eq!(report.verdict, KillVerdict::InsufficientData);
}
