use super::{NOON_MS, row};
use crate::proof_lane::admission::{self, BudgetUsage, utc_day_start};
use crate::proof_lane::config::ProofConfig;
use crate::proof_lane::head_range::{Hunk, head_range, hunks_by_head_path};
use crate::proof_lane::ledger::ProofOutcome;
use crate::proof_lane::plan::{Candidate, SkipReason, select};

fn candidate(node_ref: &str, path: &str, kind: &str, digest: &str) -> Candidate {
    Candidate {
        node_ref: node_ref.into(),
        path: path.into(),
        symbol_identity: Some(node_ref.into()),
        kind: kind.into(),
        start_line: 2,
        end_line: 3,
        content_digest: digest.into(),
    }
}

fn enabled(risk: &[&str]) -> ProofConfig {
    ProofConfig {
        enabled: true,
        risk_paths: risk.iter().map(|glob| glob.to_string()).collect(),
        ..ProofConfig::default()
    }
}

fn reasons(skipped: &[crate::proof_lane::plan::Skipped]) -> Vec<SkipReason> {
    skipped.iter().map(|skipped| skipped.reason).collect()
}

#[test]
fn risk_scope_and_kind_filter_before_anything_else() {
    let candidates = vec![
        candidate("f", "src/core/a.py", "function", "d1"),
        candidate("g", "docs/x.py", "function", "d2"),
        candidate("C", "src/core/a.py", "class", "d3"),
    ];
    let (targets, skipped, _) = select(
        candidates.clone(),
        &enabled(&["src/core/**"]),
        &[],
        BudgetUsage::default(),
    );
    assert_eq!(
        targets
            .iter()
            .map(|t| t.node_ref.as_str())
            .collect::<Vec<_>>(),
        ["f"]
    );
    assert_eq!(
        reasons(&skipped),
        [SkipReason::NotInRiskScope, SkipReason::NotCallable]
    );
    // Empty risk_paths selects nothing.
    let (targets, skipped, _) = select(candidates, &enabled(&[]), &[], BudgetUsage::default());
    assert!(targets.is_empty());
    assert_eq!(skipped.len(), 3);
}

#[test]
fn freshness_needs_the_same_node_and_the_same_head_digest() {
    let rows = vec![
        row("f", "d1", ProofOutcome::Proved, NOON_MS),
        row("g", "d2", ProofOutcome::Refuted, NOON_MS),
        row("h", "old", ProofOutcome::Proved, NOON_MS),
        row("k", "d4", ProofOutcome::Unknown, NOON_MS),
    ];
    let candidates = vec![
        candidate("f", "src/a.py", "function", "d1"),
        candidate("g", "src/a.py", "method", "d2"),
        candidate("h", "src/a.py", "function", "new"),
        candidate("k", "src/a.py", "function", "d4"),
    ];
    let mut config = enabled(&["src/**"]);
    config.budget.max_targets_per_pr = 10;
    let (targets, skipped, _) = select(candidates, &config, &rows, BudgetUsage::default());
    assert_eq!(
        reasons(&skipped),
        [SkipReason::FreshProved, SkipReason::FreshRefuted]
    );
    // A stale digest and an indecisive outcome are attempted again.
    assert_eq!(
        targets
            .iter()
            .map(|t| t.node_ref.as_str())
            .collect::<Vec<_>>(),
        ["h", "k"]
    );
}

#[test]
fn a_callers_assumed_contract_never_makes_the_callee_fresh() {
    let mut caller = row("caller", "dc", ProofOutcome::Proved, NOON_MS);
    caller.assumptions = vec!["callee returns >= 0".into(), "callee".into()];
    let (targets, skipped, _) = select(
        vec![candidate("callee", "src/a.py", "function", "dc")],
        &enabled(&["src/**"]),
        &[caller],
        BudgetUsage::default(),
    );
    assert!(skipped.is_empty());
    assert_eq!(targets.len(), 1);
}

#[test]
fn budgets_refuse_in_order_and_name_the_budget() {
    let candidates: Vec<Candidate> = (0..4)
        .map(|index| candidate(&format!("f{index}"), "src/a.py", "function", "d"))
        .collect();
    // Per PR: two targets, then budget_pr.
    let (targets, skipped, usage) = select(
        candidates.clone(),
        &enabled(&["src/**"]),
        &[],
        BudgetUsage::default(),
    );
    assert_eq!(targets.len(), 2);
    assert_eq!(
        reasons(&skipped),
        [SkipReason::BudgetPr, SkipReason::BudgetPr]
    );
    assert_eq!(
        skipped[0].detail.as_deref(),
        Some("[proof.budget] max_targets_per_pr")
    );
    assert_eq!(usage.tokens_today, 1_600_000);
    // Per day runs.
    let mut config = enabled(&["src/**"]);
    config.budget.max_targets_per_pr = 10;
    let spent = BudgetUsage {
        runs_today: 9,
        ..BudgetUsage::default()
    };
    let (targets, skipped, _) = select(candidates.clone(), &config, &[], spent);
    assert_eq!(targets.len(), 1);
    assert_eq!(skipped[0].reason, SkipReason::BudgetDayRuns);
    // Per day tokens: one more 800,000 reservation fits under 6,000,000, a second would not.
    let spent = BudgetUsage {
        tokens_today: 4_900_000,
        ..BudgetUsage::default()
    };
    let (targets, skipped, _) = select(candidates, &config, &[], spent);
    assert_eq!(targets.len(), 1);
    assert_eq!(skipped[0].reason, SkipReason::BudgetDayTokens);
}

#[test]
fn admission_counts_only_the_current_utc_day() {
    let day = utc_day_start(NOON_MS);
    assert_eq!(day, NOON_MS - 12 * 3_600_000);
    // A refusal spent nothing, as real `skipped_budget` rows record.
    let mut refusal = row("d", "4", ProofOutcome::SkippedBudget, day + 5);
    refusal.tokens = Default::default();
    let rows = vec![
        row("a", "1", ProofOutcome::Proved, day - 1),
        row("b", "2", ProofOutcome::Unknown, day),
        row("c", "3", ProofOutcome::Error, day + 86_399_999),
        refusal,
    ];
    let usage = admission::usage(&rows, NOON_MS, Some(7), None);
    assert_eq!(usage.runs_today, 2);
    assert_eq!(usage.tokens_today, 3_000);
    // Every run row of the session counts toward the PR, whatever its day.
    assert_eq!(usage.pr_targets, 3);
    // Just after midnight the previous day's runs no longer count.
    let next = admission::usage(&rows, day + 86_400_000, None, Some(70));
    assert_eq!(
        (next.runs_today, next.tokens_today, next.pr_targets),
        (0, 0, 3)
    );
    let other_pr = admission::usage(&rows, NOON_MS, Some(8), Some(71));
    assert_eq!(other_pr.pr_targets, 0);
}

#[test]
fn head_ranges_follow_insertions_deletions_and_edits() {
    let patch = "diff --git a/src/a.py b/src/a.py\n--- a/src/a.py\n+++ b/src/a.py\n\
                 @@ -1,0 +2,2 @@\n+x\n+--- not a header\n@@ -10,2 +12,3 @@\n-a\n-b\n+c\n+d\n+e\n\
                 diff --git a/gone.py b/gone.py\n--- a/gone.py\n+++ /dev/null\n@@ -1,3 +0,0 @@\n-1\n-2\n-3\n";
    let hunks = hunks_by_head_path(patch);
    assert_eq!(hunks.len(), 1, "{hunks:?}");
    let file = &hunks["src/a.py"];
    assert_eq!(
        file[0],
        Hunk {
            old_start: 1,
            old_count: 0,
            new_start: 2,
            new_count: 2
        }
    );
    // Before every hunk: unchanged. Inside the edited region: its new lines.
    assert_eq!(head_range(file, 1, 1), Some((1, 1)));
    assert_eq!(head_range(file, 5, 9), Some((7, 11)));
    assert_eq!(head_range(file, 8, 11), Some((10, 14)));
    assert_eq!(head_range(file, 20, 22), Some((23, 25)));
    // A symbol whose lines were all deleted is gone.
    let deletion = [Hunk {
        old_start: 4,
        old_count: 3,
        new_start: 3,
        new_count: 0,
    }];
    assert_eq!(head_range(&deletion, 4, 6), None);
    assert_eq!(head_range(&deletion, 2, 8), Some((2, 5)));
}

#[test]
fn a_change_without_graph_units_is_unavailable_and_plans_nothing() {
    let (dir, base) = super::repo_with(&[("src/a.py", "def f():\n    return 1\n")]);
    let root = dir.path().canonicalize().unwrap();
    let head = super::commit(&root, &[("src/a.py", "def f():\n    return 2\n")]);
    let request = crate::proof_lane::ProofRequest {
        main_root: root.clone(),
        checkout: root.clone(),
        session_id: Some(7),
        pr: None,
        session_base: Some(base),
        base: None,
        head,
        scratch: root.join("scratch"),
    };
    let plan = crate::proof_lane::plan(&enabled(&["src/**"]), &request, NOON_MS);
    assert!(plan.targets.is_empty());
    assert_eq!(plan.changed_symbols_status, "unavailable");
    assert_eq!(reasons(&plan.skipped), [SkipReason::UnavailableUnits]);
}
