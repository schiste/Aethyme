//! Reducing runs to a verdict.

use super::*;

/// The latest run of each name. A rerun or a re-trigger leaves the older run
/// on the commit, typically `cancelled`; only the newest one says anything
/// about the commit now.
pub fn latest_runs(runs: &[RunState]) -> Vec<RunState> {
    let mut latest: BTreeMap<&str, &RunState> = BTreeMap::new();
    for run in runs {
        if latest
            .get(run.name.as_str())
            .is_none_or(|current| run.newer_than(current))
        {
            latest.insert(run.name.as_str(), run);
        }
    }
    latest.into_values().cloned().collect()
}

/// The latest runs of a merge commit, with each cancelled one replaced by the
/// newest later run of its workflow on the branch. A workflow that cancels
/// superseded runs says nothing about a merge commit that was followed quickly
/// by another, and the later run tests a tree containing that commit, so it
/// decides. A cancelled run nothing followed stays, and fails the commit: nobody
/// tested it.
pub fn follow_superseded(runs: &[RunState], later: &[RunState]) -> Vec<RunState> {
    latest_runs(runs)
        .into_iter()
        .map(|run| {
            if !run.cancelled() {
                return run;
            }
            later
                .iter()
                .filter(|candidate| candidate.name == run.name && candidate.newer_than(&run))
                .fold(None, |newest: Option<&RunState>, candidate| match newest {
                    Some(current) if !candidate.newer_than(current) => Some(current),
                    _ => Some(candidate),
                })
                .cloned()
                .unwrap_or(run)
        })
        .collect()
}

pub fn run_verdict(runs: &[RunState]) -> RunVerdict {
    let latest = latest_runs(runs);
    if latest.is_empty() {
        return RunVerdict::Absent;
    }
    let failed: Vec<String> = latest
        .iter()
        .filter(|run| run.completed() && !run.passed())
        .map(|run| {
            format!(
                "{} ({})",
                run.name,
                run.conclusion.as_deref().unwrap_or("no conclusion")
            )
        })
        .collect();
    if !failed.is_empty() {
        return RunVerdict::Failed { failed };
    }
    let pending: Vec<String> = latest
        .iter()
        .filter(|run| !run.completed())
        .map(|run| run.name.clone())
        .collect();
    if !pending.is_empty() {
        return RunVerdict::Pending { pending };
    }
    RunVerdict::Passed {
        names: latest.into_iter().map(|run| run.name).collect(),
    }
}
