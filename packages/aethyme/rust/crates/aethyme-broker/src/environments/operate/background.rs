//! Background jobs of the supervisor.

use super::{LifecycleWork, open};
use crate::environments::lifecycle::Lifecycle;
use crate::environments::store::EnvironmentStore;

/// Redeploy shared environments whose ref moved, once per repository that
/// has any.
pub(super) fn sync_shared_environments(lifecycle: &mut Lifecycle) {
    let Ok(records) = lifecycle.store.list(None) else {
        return;
    };
    let mut repositories: Vec<(String, std::path::PathBuf)> = records
        .iter()
        .filter(|r| matches!(r.owner, super::super::compile::EnvironmentOwner::Ref { .. }))
        .filter_map(|r| {
            r.main_root
                .clone()
                .map(|root| (r.repository.clone(), root.into()))
        })
        .collect();
    repositories.sort();
    repositories.dedup();
    let host = super::super::load_host_file()
        .ok()
        .and_then(|(_, loaded)| loaded.value.ok())
        .unwrap_or_default();
    for (repository, main_root) in repositories {
        match lifecycle.sync_shared(&main_root, &repository, &host) {
            Ok(actions) => {
                for action in actions {
                    eprintln!("aethyme env supervisor: {action}");
                }
            }
            Err(error) => crate::warn_unrecorded("sync shared environments", Err::<(), _>(error)),
        }
    }
}

impl LifecycleWork {
    /// Start `job` on its own thread unless the previous one is still
    /// running. Returns whether it started.
    pub fn start_shared_sync(&mut self, job: impl FnOnce() + Send + 'static) -> bool {
        if self.shared_sync.as_ref().is_some_and(|h| !h.is_finished()) {
            return false;
        }
        if let Some(finished) = self.shared_sync.take()
            && finished.join().is_err()
        {
            eprintln!("warning: aethyme env supervisor: shared environment sync panicked");
        }
        self.shared_sync = Some(std::thread::spawn(job));
        true
    }
}

/// Look at the prebuilds of every supervised repository (#1237). Failures
/// are warnings: each is recorded on the prebuild and reported through its
/// outcome rule.
pub(super) fn run_prebuilds(roots: &std::collections::BTreeSet<std::path::PathBuf>) {
    let Ok((mut lifecycle, _)) = open("supervisor prebuild", false) else {
        return;
    };
    let host = match super::super::prebuild::host_file() {
        Ok(host) => host,
        Err(error) => {
            eprintln!(
                "warning: aethyme env supervisor: prebuilds: host environments file: {error}"
            );
            return;
        }
    };
    for root in roots {
        let mut reporter = super::super::prebuild::RepositoryReporter { main_root: root };
        match super::super::prebuild::run_for_repository(
            &mut lifecycle,
            root,
            &host,
            false,
            None,
            &mut reporter,
        ) {
            Ok(reports) => {
                for report in reports.iter().filter(|r| {
                    matches!(r.result, "failed" | "error")
                        || r.result == "not_approved" && r.detail.is_some()
                }) {
                    eprintln!(
                        "warning: aethyme env supervisor: prebuild {} for {}: {}",
                        report.name,
                        root.display(),
                        report.detail.as_deref().unwrap_or(report.result)
                    );
                }
            }
            Err(error) => eprintln!(
                "warning: aethyme env supervisor: prebuilds for {}: {error}",
                root.display()
            ),
        }
    }
}

/// Evaluate the budget outcomes of every repository with environments on
/// this host. Failures are warnings: a refused or failed issue write is
/// retried on the metric's next window.
pub(super) fn run_budget_outcomes(roots: &std::collections::BTreeSet<std::path::PathBuf>) {
    let Ok(mut store) = EnvironmentStore::open_default() else {
        return;
    };
    for root in roots {
        match super::super::budget_outcomes::act_for_repository(root, &mut store) {
            Ok(Some(outcomes)) => {
                for action in outcomes.actions.iter().filter(|a| a.status == "failed") {
                    eprintln!(
                        "warning: aethyme env supervisor: budget issue for {} not written: {}",
                        action.action.metric, action.detail
                    );
                }
            }
            Ok(None) => {}
            Err(error) => eprintln!(
                "warning: aethyme env supervisor: budget outcomes for {}: {error}",
                root.display()
            ),
        }
    }
}
