//! Waiting for a gate child.

use super::*;

pub(super) fn wait_gate_child(
    child: &mut std::process::Child,
    context: &GateCommandContext<'_>,
    process_group: i32,
    collector: &std::sync::Arc<std::sync::Mutex<bounded_log::BoundedGateLog>>,
    drain_failed: &std::sync::atomic::AtomicBool,
    resource_stop_requested: &std::sync::atomic::AtomicBool,
) -> (Result<std::process::ExitStatus, std::io::Error>, bool) {
    wait_gate_child_with_signaler(
        child,
        context,
        process_group,
        collector,
        drain_failed,
        resource_stop_requested,
        signal_owned_process_group,
    )
}

pub(super) fn wait_gate_child_with_signaler(
    child: &mut std::process::Child,
    context: &GateCommandContext<'_>,
    process_group: i32,
    collector: &std::sync::Arc<std::sync::Mutex<bounded_log::BoundedGateLog>>,
    drain_failed: &std::sync::atomic::AtomicBool,
    resource_stop_requested: &std::sync::atomic::AtomicBool,
    mut signal_group: impl FnMut(i32, i32) -> std::io::Result<()>,
) -> (Result<std::process::ExitStatus, std::io::Error>, bool) {
    let deadline = context.timeout_seconds.map(Duration::from_secs);
    let mut timed_out = false;
    let status = 'wait: loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                timed_out = command_completion_is_late(context.absolute_deadline);
                break Ok(status);
            }
            Ok(None)
                if drain_failed.load(std::sync::atomic::Ordering::Acquire)
                    || resource_stop_requested.load(std::sync::atomic::Ordering::Acquire)
                    || context.progress.early_verification_cancelled() == Some(true) =>
            {
                let renewal_failed =
                    resource_stop_requested.load(std::sync::atomic::Ordering::Acquire);
                if renewal_failed {
                    collector
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .write_note(
                            b"aethyme: host resource lease renewal failed; stopping the gate while its leader is still owned\n",
                        );
                }
                // Only this waiter handles interruption. The
                // branch is reached after `try_wait()` returned `None`, so
                // the leader is still unreaped and the process-group id has
                // not been released for reuse.
                signal_group_and_note(&mut signal_group, process_group, libc::SIGTERM, collector);
                let grace_deadline = Instant::now() + Duration::from_secs(1);
                let final_status = loop {
                    match child.try_wait() {
                        Ok(Some(status)) => break Ok(status),
                        Ok(None) if Instant::now() >= grace_deadline => {
                            signal_group_and_note(
                                &mut signal_group,
                                process_group,
                                libc::SIGKILL,
                                collector,
                            );
                            break child.wait();
                        }
                        Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                        Err(error) => break Err(error),
                    }
                };
                break 'wait final_status;
            }
            Ok(None)
                if deadline.is_some_and(|deadline| context.started.elapsed() >= deadline)
                    || context
                        .absolute_deadline
                        .is_some_and(|cutoff| Instant::now() >= cutoff) =>
            {
                timed_out = true;
                let seconds = context.timeout_seconds.unwrap_or_default();
                let load_at_timeout = load_average_1m()
                    .zip(logical_cpu_count())
                    .filter(|(load_1m, cpus)| load_1m.is_finite() && *load_1m >= 0.0 && *cpus > 0)
                    .map(|(load_1m, cpus)| crate::gate_admission::LoadSample { load_1m, cpus });
                let diagnostic = format_gate_timeout_diagnostic(
                    context.configured_timeout_seconds,
                    seconds,
                    context.environment,
                    load_at_timeout,
                );
                collector
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .write_note(diagnostic.as_bytes());
                signal_group_and_note(&mut signal_group, process_group, libc::SIGTERM, collector);
                let grace_deadline = Instant::now() + Duration::from_secs(1);
                let final_status = loop {
                    match child.try_wait() {
                        Ok(Some(status)) => break Ok(status),
                        Ok(None) if Instant::now() >= grace_deadline => {
                            signal_group_and_note(
                                &mut signal_group,
                                process_group,
                                libc::SIGKILL,
                                collector,
                            );
                            break child.wait();
                        }
                        Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                        Err(error) => break Err(error),
                    }
                };
                break 'wait final_status;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(error) => break Err(error),
        }
    };
    (status, timed_out)
}
