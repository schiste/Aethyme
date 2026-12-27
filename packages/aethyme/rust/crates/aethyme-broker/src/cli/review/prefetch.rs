//! Provider reads started together.

use super::*;

/// The read-only provider reads a review run makes, started together.
///
/// They were sequential `gh` calls, most of `review_on_push`'s 4.2 s average
/// (15 pushes, 2026-11-12), and none depends on another or on the change read.
/// Each runs on its own thread under the run's span recorder. Only `gh` runs
/// there: Git reads stay on the calling thread, whose deadline, isolation and
/// telemetry are thread-local.
pub(super) struct ProviderPrefetch {
    pub(super) snapshot: std::thread::JoinHandle<Option<crate::ProviderPullRequest>>,
    pub(super) pr_facts: std::thread::JoinHandle<Result<crate::PrProjectionFacts, UsageError>>,
    /// Only for `--from-provider`; a local change is classified from Git.
    pub(super) diff: Option<std::thread::JoinHandle<Option<Vec<String>>>>,
}

impl ProviderPrefetch {
    pub(super) fn start(
        root: &Path,
        change_root: &Path,
        repository: &str,
        pull_request: i64,
        with_diff: bool,
    ) -> Self {
        fn spawn<T: Send + 'static>(
            name: &'static str,
            read: impl FnOnce() -> T + Send + 'static,
        ) -> std::thread::JoinHandle<T> {
            let recorder = crate::phase_telemetry::active();
            std::thread::spawn(move || {
                let _installed = recorder.map(crate::phase_telemetry::install);
                let _span = crate::phase_telemetry::span(name);
                read()
            })
        }
        let snapshot = {
            let (root, repository) = (root.to_path_buf(), repository.to_string());
            spawn("review_run_snapshot_read", move || {
                read_pull_request_snapshot(&root, &repository, pull_request)
            })
        };
        let pr_facts = {
            let (root, repository) = (change_root.to_path_buf(), repository.to_string());
            spawn("review_run_pr_facts_read", move || {
                read_pull_request_facts(&root, &repository, pull_request)
            })
        };
        let diff = with_diff.then(|| {
            let (root, repository) = (root.to_path_buf(), repository.to_string());
            spawn("review_run_diff_read", move || {
                read_pull_request_diff(&root, &repository, pull_request)
            })
        });
        Self {
            snapshot,
            pr_facts,
            diff,
        }
    }
}

/// One prefetched read's answer, `None` when its thread panicked. The time the
/// run still waits for it is `review_run_prefetch_wait`.
pub(super) fn joined<T>(read: std::thread::JoinHandle<T>) -> Option<T> {
    let _span = crate::phase_telemetry::span("review_run_prefetch_wait");
    read.join().ok()
}
