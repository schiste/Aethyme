//! The supervisor loop.

use super::{
    ExecutableWatch, ExitReason, SIGNALLED, SUPERVISOR_LOCK, SupervisorConfig, SupervisorRecord,
    SupervisorWork, describe_exit, publish, record_exit, withdraw,
};
use crate::environments::identity::ProcessIdentity;
use crate::file_lock::{ExclusiveFileLock, open_lock_file};
use std::time::{Duration, Instant};
use std::{fs, io};

/// Run the supervisor loop in this process until it lingers out.
///
/// Its start and exit are written to stderr (the supervisor log) and the exit
/// to [`SUPERVISOR_EXIT`], including a panic in the work (#1521).
pub fn run(
    config: &SupervisorConfig,
    work: &mut dyn SupervisorWork,
    stop: &dyn Fn() -> bool,
) -> io::Result<ExitReason> {
    fs::create_dir_all(&config.root)?;
    crate::host_state::protect_host_state_path(&config.root, true)?;
    let Some(lock) =
        ExclusiveFileLock::try_acquire(open_lock_file(&config.root.join(SUPERVISOR_LOCK))?)?
    else {
        return Ok(ExitReason::AlreadyRunning);
    };
    let pid = std::process::id() as i32;
    let identity = ProcessIdentity::capture(pid)
        .ok_or_else(|| io::Error::other("cannot read this process's own identity"))?;
    let record = SupervisorRecord {
        identity,
        started_at_ms: now_ms(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    };
    publish(&config.root, &record)?;
    eprintln!(
        "aethyme env supervisor started: version {}, pid {pid}, linger {}s, tick {}ms",
        record.version,
        config.linger.as_secs(),
        config.tick.as_millis()
    );
    let looped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        supervise(config, work, stop)
    }));
    let reason = match &looped {
        Ok(reason) => describe_exit(*reason, config),
        Err(payload) => format!("panic: {}", panic_message(payload.as_ref())),
    };
    eprintln!("aethyme env supervisor exiting: {reason}");
    crate::warn_unrecorded(
        "record the supervisor's exit",
        record_exit(&config.root, &record, &reason),
    );
    withdraw(&config.root, pid);
    drop(lock);
    match looped {
        Ok(reason) => Ok(reason),
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

fn supervise(
    config: &SupervisorConfig,
    work: &mut dyn SupervisorWork,
    stop: &dyn Fn() -> bool,
) -> ExitReason {
    let signalled = || SIGNALLED.load(std::sync::atomic::Ordering::Relaxed) != 0;
    let mut idle_since: Option<Instant> = None;
    let mut executable = config.executable.as_deref().and_then(ExecutableWatch::new);
    loop {
        if stop() {
            return ExitReason::Stopped;
        }
        if signalled() {
            return ExitReason::Signal;
        }
        if executable.as_mut().is_some_and(ExecutableWatch::replaced) {
            return ExitReason::Replaced;
        }
        let outcome = work.tick();
        if outcome.needs_supervisor {
            idle_since = None;
        } else {
            let since = *idle_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= config.linger {
                return ExitReason::Linger;
            }
        }
        // Sleep in short slices so a signal ends the loop promptly.
        let woke = Instant::now() + config.tick;
        while Instant::now() < woke && !signalled() {
            std::thread::sleep(config.tick.min(Duration::from_millis(200)));
        }
    }
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-string payload".into())
}

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
