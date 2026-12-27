//! Which output roots are shared.

use super::*;

/// The outermost Git-ignored directory holding each declared output, relative
/// to the checkout: `node_modules/` gives `node_modules`, and
/// `backend/.venv/bin/pytest` gives `backend/.venv` when `backend` is tracked
/// and `.venv` is ignored. Tracked paths are never a root, so a pass never
/// rewrites a tracked file. Nested roots collapse into the outer one.
pub(crate) fn output_roots<'a>(
    worktree: &Path,
    outputs: impl IntoIterator<Item = &'a str>,
    mut check: impl FnMut(&[String]) -> Option<std::collections::BTreeSet<String>>,
) -> Vec<String> {
    use std::collections::BTreeSet;
    let mut pending = outputs
        .into_iter()
        .filter_map(|output| {
            let parts = output
                .trim_end_matches(['/', '\\'])
                .split('/')
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>();
            (!parts.is_empty() && !parts.iter().any(|v| matches!(*v, "." | ".."))).then_some(parts)
        })
        .collect::<Vec<_>>();
    let mut roots = BTreeSet::new();
    let mut depth = 1;
    while !pending.is_empty() {
        let mut candidates = BTreeSet::new();
        pending.retain(|parts| {
            let name = parts[..depth].join("/");
            let real = fs::symlink_metadata(worktree.join(&name))
                .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink());
            if real {
                candidates.insert(name);
            }
            real
        });
        if candidates.is_empty() {
            break;
        }
        let Some(ignored) = check(&candidates.into_iter().collect::<Vec<_>>()) else {
            crate::phase_telemetry::add("prepare_ignore_incomplete", Duration::ZERO);
            return Vec::new();
        };
        pending.retain(|parts| parts.len() > depth && !ignored.contains(&parts[..depth].join("/")));
        roots.extend(ignored);
        depth += 1;
    }
    roots.into_iter().collect()
}

/// Why sharing cannot run at all, or `None` when it can.
pub(crate) fn skip_reason(import_method: PackageImportMethod, roots: &[String]) -> Option<String> {
    match import_method {
        PackageImportMethod::Clone if roots.is_empty() => {
            Some("no declared output lies in a Git-ignored directory".into())
        }
        PackageImportMethod::Clone => None,
        PackageImportMethod::Hardlink => Some(
            "the volume hard-links but cannot clone; a shared hard link would let one checkout's write reach the others"
                .into(),
        ),
        PackageImportMethod::Copy => Some(
            "the package store cannot clone into this checkout (another volume, or no clone primitive)"
                .into(),
        ),
    }
}

/// Run the pass. `tick` is called about every five seconds and between
/// roots; returning `false` stops the pass (the caller lost its lease).
pub(crate) fn share_outputs(
    request: &OutputShareRequest<'_>,
    tick: &mut dyn FnMut() -> bool,
) -> OutputShareReport {
    share_outputs_settled(request, verified::SETTLE, tick)
}

/// [`share_outputs`] with the age an entry needs to be recorded as verified.
pub(super) fn share_outputs_settled(
    request: &OutputShareRequest<'_>,
    settle: Duration,
    tick: &mut dyn FnMut() -> bool,
) -> OutputShareReport {
    let started = Instant::now();
    if let Some(reason) = skip_reason(request.import_method, &request.roots) {
        let mut report = OutputShareReport::skipped(reason);
        report.roots = request.roots.clone();
        return report;
    }
    let pool = request.store.join(OUTPUT_POOL_DIR);
    if let Err(error) = package_store::ensure_real_directory(&pool) {
        let mut report =
            OutputShareReport::skipped(format!("the output pool is unusable: {error}"));
        report.roots = request.roots.clone();
        return report;
    }
    let mut spent = Spent::default();
    let entries = timed(&mut spent.record, || {
        VerifiedEntries::load(&pool, settle, super::super::now_ms())
    });
    let mut pass = Pass {
        pool,
        deadline: started + request.budget,
        last_tick: started,
        report: OutputShareReport {
            roots: request.roots.clone(),
            verification_record_ignored: entries.record_ignored,
            ..OutputShareReport::default()
        },
        unique_before: 0,
        unique_after: 0,
        estimated: false,
        stop: None,
        temp_counter: 0,
        entries,
        spent,
    };
    let sweeping = Instant::now();
    pass.sweep_pool_temporaries();
    pass.spent.sweep += sweeping.elapsed();
    for root in &request.roots {
        if pass.stop.is_some() {
            break;
        }
        if !tick() {
            pass.stop = Some("the shared-cache lease could not be renewed".into());
            break;
        }
        pass.last_tick = Instant::now();
        let path = request.worktree.join(root);
        let sampling = Instant::now();
        let shared = pass.already_shared(&path);
        pass.spent.sample += sampling.elapsed();
        if shared {
            pass.report.roots_already_shared.push(root.clone());
            continue;
        }
        pass.walk(&path, tick);
    }
    pass.save_record();
    pass.spent.record();
    let Pass {
        mut report,
        unique_before,
        unique_after,
        estimated,
        stop,
        ..
    } = pass;
    report.state = Some(if stop.is_some() {
        OutputShareState::Partial
    } else {
        OutputShareState::Complete
    });
    report.fallback_reason = stop;
    report.unique_bytes_before = Some(unique_before);
    report.unique_bytes_after = Some(unique_after);
    report.unique_bytes_method = Some(if estimated {
        UniqueBytesMethod::AllocatedUpperBound
    } else {
        UniqueBytesMethod::BlockSharing
    });
    report.elapsed_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    report
}
