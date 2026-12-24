//! Metric reports for a repository.

use super::{MetricReport, metric};
use crate::environments::spec::BudgetsSpec;
use crate::environments::store::Timing;
use std::collections::{BTreeMap, BTreeSet};

/// Every budgeted or measured metric of one repository, time metrics first.
/// `timings` are oldest first; `footprints` are byte samples per profile,
/// oldest first.
pub fn report(
    budgets: &BudgetsSpec,
    timings: &BTreeMap<String, Vec<Timing>>,
    footprints: &BTreeMap<String, Vec<u64>>,
) -> Vec<MetricReport> {
    let mut reports = Vec::new();
    let names: BTreeSet<&String> = budgets.seconds.keys().chain(timings.keys()).collect();
    for name in names {
        let recorded = timings.get(name).map(Vec::as_slice).unwrap_or_default();
        let values: Vec<f64> = recorded
            .iter()
            .filter(|t| t.ok)
            .map(|t| t.seconds)
            .collect();
        let failures = recorded.iter().filter(|t| !t.ok).count();
        reports.push(metric(
            name.clone(),
            "seconds",
            budgets.seconds.get(name).copied(),
            &values,
            failures,
        ));
    }
    let profiles: BTreeSet<&String> = budgets.memory_mib.keys().chain(footprints.keys()).collect();
    for profile in profiles {
        let values: Vec<f64> = footprints
            .get(profile)
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .map(|bytes| *bytes as f64 / (1024.0 * 1024.0))
            .collect();
        reports.push(metric(
            format!("memory.{profile}"),
            "memory_mib",
            budgets.memory_mib.get(profile).copied(),
            &values,
            0,
        ));
    }
    reports
}

/// Only the metrics whose status is `over` (p50 above budget).
pub fn over_budget(reports: Vec<MetricReport>) -> Vec<MetricReport> {
    reports.into_iter().filter(|m| m.status == "over").collect()
}

/// The repository's over-budget metrics, for `doctor` (#1239). Empty when the
/// repository declares no environments file, the file does not parse, or
/// nothing was recorded on this host: doctor reports budgets, never fails on
/// them.
pub fn repository_over_budget(
    repo_root: &std::path::Path,
    repo: &crate::GitRepo,
) -> Vec<MetricReport> {
    let Ok(Some(loaded)) = super::super::load_repository_file(repo_root) else {
        return Vec::new();
    };
    let Ok(file) = loaded.value else {
        return Vec::new();
    };
    let Ok(Some(store)) = super::super::store::EnvironmentStore::open_default_read_only() else {
        return Vec::new();
    };
    let repository = crate::gates::git_origin_fingerprint(repo);
    let timings = store.timings(&repository).unwrap_or_default();
    let footprints = store.footprints(&repository).unwrap_or_default();
    over_budget(report(&file.budgets, &timings, &footprints))
}
