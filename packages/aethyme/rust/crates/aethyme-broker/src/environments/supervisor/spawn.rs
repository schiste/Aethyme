//! Starting a supervisor when none runs.

use super::{SPAWN_LOCK, SPAWN_WAIT, SUPERVISOR_LOG, SupervisorStatus, status};
use crate::environments::logs::open_for_append;
use crate::file_lock::{ExclusiveFileLock, open_lock_file};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{fs, io};

/// [`ensure_running`] with this program, which must be an Aethyme one. Broker
/// code also runs inside test programs: there `env supervise` ran every test
/// with `env` or `supervise` in its name, beside the tests of the suite.
pub fn ensure_running_self(root: &Path) -> io::Result<SupervisorStatus> {
    if !aethyme_engine::build_identity::is_installed() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this program is not an Aethyme program and cannot supervise",
        ));
    }
    ensure_running(root, &std::env::current_exe()?)
}

/// Start a supervisor unless one is running, and wait until it has
/// published its record. Concurrent callers start exactly one.
pub fn ensure_running(root: &Path, executable: &Path) -> io::Result<SupervisorStatus> {
    let current = status(root);
    if current.running() {
        return Ok(current);
    }
    fs::create_dir_all(root)?;
    crate::host_state::protect_host_state_path(root, true)?;
    let spawn_lock = ExclusiveFileLock::acquire(open_lock_file(&root.join(SPAWN_LOCK))?)?;
    let current = status(root);
    if current.running() {
        return Ok(current);
    }
    let log = open_for_append(&root.join(SUPERVISOR_LOG))?;
    let mut command = Command::new(executable);
    command
        .args(["env", "supervise"])
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    detach(&mut command);
    // Under the process-wide spawn lock: this runs on a background thread of
    // report commands, and a supervisor that inherited another spawn's pipe
    // would hold it open for its whole linger.
    let mut child = crate::bounded_output::spawn_serialized(&mut command)?;
    let child_pid = child.id() as i32;
    let deadline = Instant::now() + SPAWN_WAIT;
    loop {
        let observed = status(root);
        if observed.running() && observed.pid == Some(child_pid) {
            drop(spawn_lock);
            // Reap the child if it ever exits so it never lingers as a zombie
            // of this short-lived command; the supervisor is in its own group.
            std::thread::spawn(move || {
                crate::warn_unrecorded("reap environment supervisor process", child.wait());
            });
            return Ok(observed);
        }
        if let Ok(Some(exit)) = child.try_wait() {
            // It found another live supervisor (and exited), or failed.
            let observed = status(root);
            if observed.running() {
                return Ok(observed);
            }
            return Err(io::Error::other(format!(
                "supervisor exited during start ({exit}); see {}",
                root.join(SUPERVISOR_LOG).display()
            )));
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "supervisor did not publish its record within {}s; see {}",
                    SPAWN_WAIT.as_secs(),
                    root.join(SUPERVISOR_LOG).display()
                ),
            ));
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(unix)]
fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt as _;
    // Its own process group: a terminal's ^C or a caller's group kill does
    // not take the supervisor (and the environments it parents) with it.
    command.process_group(0);
}

#[cfg(not(unix))]
fn detach(_: &mut Command) {}
