//! Related files for a push, within a deadline.

use super::*;

/// The block for a push of `head`, or `None` (with the reason recorded in the
/// command's telemetry). `main_root` is the repository's main checkout; the
/// pushed commits are in its object database.
pub fn for_push(main_root: &Path, head: &str) -> Option<RelatedBlock> {
    for_push_with(main_root, head, None, DEADLINE)
}

/// [`for_push`] with an explicit map root and deadline, for tests.
pub fn for_push_with(
    main_root: &Path,
    head: &str,
    root_override: Option<PathBuf>,
    deadline: Duration,
) -> Option<RelatedBlock> {
    try_for_push(main_root, head, root_override, deadline)
        .ok()
        .flatten()
}

/// [`for_push_with`] that says why there is no block. The reason is also
/// recorded in the command's telemetry.
pub fn try_for_push(
    main_root: &Path,
    head: &str,
    root_override: Option<PathBuf>,
    deadline: Duration,
) -> Result<Option<RelatedBlock>, String> {
    let _span = phase_telemetry::span("push_related");
    let started = Instant::now();
    let timings = Arc::new(Mutex::new(Timings::default()));
    let (sender, receiver) = mpsc::channel();
    // Recording is per thread: hand the command's recorder to the worker so
    // its step spans and its git children are counted where they happen.
    let recorder = phase_telemetry::active();
    let worker = {
        let (main_root, head, timings) =
            (main_root.to_path_buf(), head.to_string(), timings.clone());
        std::thread::Builder::new()
            .name("push-related".into())
            .spawn(move || {
                let _installed = recorder.map(phase_telemetry::install);
                let outcome = compute(
                    &main_root,
                    &head,
                    root_override,
                    started + deadline,
                    &timings,
                );
                // The receiver is gone after a timeout; nothing to tell.
                sender.send(outcome).ok();
            })
    };
    let outcome = match worker {
        Err(error) => Err(format!("cannot start the related worker: {error}")),
        Ok(_) => match receiver.recv_timeout(deadline) {
            Ok(outcome) => outcome,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                phase_telemetry::add("push_related_timeout", Duration::ZERO);
                Err(format!("not ready within {} ms", deadline.as_millis()))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err("the related worker stopped without an answer".into())
            }
        },
    };
    match outcome {
        Ok(Computed {
            mut block,
            attachment,
        }) => {
            phase_telemetry::attach("push_related", attachment);
            if let (Some(block), Ok(timings)) = (block.as_mut(), timings.lock()) {
                block.steps = timings
                    .steps
                    .iter()
                    .map(|(name, took)| (*name, took.as_secs_f64() * 1000.0))
                    .collect();
            }
            Ok(block)
        }
        Err(reason) => {
            phase_telemetry::add("push_related_unavailable", Duration::ZERO);
            phase_telemetry::attach(
                "push_related",
                json!({
                    "status": "unavailable",
                    "reason": reason,
                    "elapsed_ms": started.elapsed().as_millis() as u64,
                }),
            );
            Err(reason)
        }
    }
}
