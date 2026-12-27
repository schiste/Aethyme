//! One run of the max-age step over every place.

use super::*;

/// The main checkouts of registered repositories that exist, from the
/// worktree roots' registrations.
fn main_checkouts(roots: &[Root]) -> Vec<PathBuf> {
    let mut checkouts: BTreeSet<PathBuf> = BTreeSet::new();
    for root in roots
        .iter()
        .filter(|root| root.kind == RootKind::WorktreeRoot)
    {
        for repository in &root.repositories {
            if repository.join(".git").exists() && is_real_directory(repository) {
                checkouts.insert(repository.clone());
            }
        }
    }
    checkouts.into_iter().collect()
}

/// Run the step over `roots` (see the module); `None` when the max age is
/// off.
pub fn run(
    roots: &[Root],
    budgets: &Budgets,
    deadline: Instant,
    pace: Duration,
    lock: Option<&mut WorkerLock>,
) -> Option<ArtifactAgeReport> {
    let max_age = budgets.artifact_max_age()?;
    let _span = crate::phase_telemetry::span("storage_artifact_age");
    let mut step = Step {
        max_age,
        now_ms: super::super::now_ms(),
        deadline,
        pace,
        lock,
        report: ArtifactAgeReport {
            max_age_hours: budgets.artifact_max_age_hours,
            stop: "done".into(),
            ..ArtifactAgeReport::default()
        },
    };
    // Session scratch targets: outside every checkout.
    for root in roots
        .iter()
        .filter(|root| root.kind == RootKind::WorktreeRoot)
    {
        if step.stopped() {
            break;
        }
        let mut found = Found::default();
        {
            let _span = crate::phase_telemetry::span("storage_artifact_age_discover");
            scratch_targets(&root.path, &mut found);
        }
        step.sweep(&found.staged);
        for target in &found.targets {
            if step.stopped() {
                break;
            }
            step.handle_target(SESSION_SCRATCH_BUILD, target, Some(true));
        }
    }
    // Main-checkout targets: only untracked, ignored ones.
    for checkout in main_checkouts(roots) {
        if step.stopped() {
            break;
        }
        let mut found = Found::default();
        {
            let _span = crate::phase_telemetry::span("storage_artifact_age_discover");
            main_checkout_targets(&checkout, &mut found);
        }
        step.sweep(&found.staged);
        for target in &found.targets {
            if step.stopped() {
                break;
            }
            let untracked = target
                .strip_prefix(&checkout)
                .ok()
                .and_then(|relative| relative.to_str())
                .and_then(|relative| untracked_and_ignored(&checkout, relative));
            step.handle_target(MAIN_CHECKOUT_TARGET, target, untracked);
        }
    }
    // Leftover worktree roots in Aethyme's `worktrees` containers.
    {
        let _span = crate::phase_telemetry::span("storage_artifact_age_leftover_roots");
        let live: BTreeSet<&Path> = roots
            .iter()
            .filter(|root| root.kind == RootKind::WorktreeRoot)
            .filter(|root| {
                root.repositories
                    .iter()
                    .any(|repository| repository.join(".git").exists())
            })
            .map(|root| root.path.as_path())
            .collect();
        let containers: BTreeSet<PathBuf> = roots
            .iter()
            .filter(|root| {
                matches!(
                    root.kind,
                    RootKind::Storage | RootKind::HostCache | RootKind::HostState
                )
            })
            .map(|root| root.path.join("worktrees"))
            .filter(|container| is_real_directory(container))
            .collect();
        'containers: for container in containers {
            for name in names(&container) {
                if step.stopped() {
                    break 'containers;
                }
                if name.starts_with('.') {
                    continue;
                }
                let path = container.join(&name);
                if !is_real_directory(&path) {
                    continue;
                }
                let registered_live = live.contains(path.as_path());
                step.handle_leftover_root(&path, registered_live);
            }
        }
    }
    let report = step.report;
    crate::phase_telemetry::add(
        match report.stop.as_str() {
            "deadline" => "storage_artifact_age_stop_deadline",
            "lock_lost" => "storage_artifact_age_stop_lock_lost",
            _ => "storage_artifact_age_stop_done",
        },
        Duration::ZERO,
    );
    crate::phase_telemetry::attach(
        "storage_artifact_age",
        serde_json::to_value(&report).unwrap_or(serde_json::Value::Null),
    );
    Some(report)
}
