//! Checking new imports within a deadline.

use super::*;

/// Newly added forbidden imports of the change between the default branch and
/// `head`, under `deadline`. Never fails: the finding says when it could not
/// answer.
pub fn check_new_imports(
    main_root: &Path,
    base_ref: &str,
    head: &str,
    policy: &BoundaryPolicy,
    root_override: Option<PathBuf>,
    deadline: Duration,
) -> ImportBoundaryFinding {
    let _span = phase_telemetry::span("review_boundary_imports_check");
    let (sender, receiver) = mpsc::channel();
    // Recording is per thread: hand the command's recorder to the worker so
    // its spans and git children are counted where they happen.
    let recorder = phase_telemetry::active();
    let worker = {
        let (main_root, base_ref, head, policy) = (
            main_root.to_path_buf(),
            base_ref.to_string(),
            head.to_string(),
            policy.clone(),
        );
        std::thread::Builder::new()
            .name("boundary-imports".into())
            .stack_size(WORKER_STACK_BYTES)
            .spawn(move || {
                let _installed = recorder.map(phase_telemetry::install);
                let finding = compute(
                    &main_root,
                    &base_ref,
                    &head,
                    &policy,
                    root_override,
                    Instant::now() + deadline,
                );
                // The receiver is gone after a timeout; nothing to tell.
                sender.send(finding).ok();
            })
    };
    match worker {
        Err(error) => unavailable(
            policy,
            format!("cannot start the import check: {error}"),
            None,
            None,
        ),
        Ok(_) => match receiver.recv_timeout(deadline) {
            Ok(finding) => finding,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                phase_telemetry::add("review_boundary_imports_timeout", Duration::ZERO);
                unavailable(
                    policy,
                    format!("not ready within {} ms", deadline.as_millis()),
                    None,
                    None,
                )
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => unavailable(
                policy,
                "the import check stopped without an answer".into(),
                None,
                None,
            ),
        },
    }
}

/// Time one step into the command's telemetry, failing when the deadline has
/// passed before it starts.
pub(super) fn timed<T>(
    name: &'static str,
    deadline: Instant,
    work: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    if Instant::now() >= deadline {
        return Err(format!("not ready in time (stopped before {name})"));
    }
    let started = Instant::now();
    let result = work();
    phase_telemetry::add(name, started.elapsed());
    result
}

fn compute(
    main_root: &Path,
    base_ref: &str,
    head: &str,
    policy: &BoundaryPolicy,
    root_override: Option<PathBuf>,
    deadline: Instant,
) -> ImportBoundaryFinding {
    let mut context: (Option<String>, Option<u64>) = (None, None);
    match compute_inner(
        main_root,
        base_ref,
        head,
        policy,
        root_override,
        deadline,
        &mut context,
    ) {
        Ok(finding) => finding,
        Err(Stop::Unavailable(reason)) => {
            phase_telemetry::add("review_boundary_imports_unavailable", Duration::ZERO);
            unavailable(policy, reason, context.0, context.1)
        }
        Err(Stop::Unknown(reason)) => {
            phase_telemetry::add("review_boundary_imports_unknown", Duration::ZERO);
            unknown(policy, reason, context.0, context.1)
        }
    }
}
