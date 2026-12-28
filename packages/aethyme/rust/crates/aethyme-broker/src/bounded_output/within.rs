//! Output within a deadline.

use super::*;

pub(super) struct LimitedChild(pub(super) std::process::Child);

impl Drop for LimitedChild {
    fn drop(&mut self) {
        match self.0.try_wait() {
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => {
                crate::warn_unrecorded("kill bounded child", self.0.kill());
                crate::warn_unrecorded("reap bounded child", self.0.wait());
            }
        }
    }
}

/// Run `command` like [`Command::output`], but kill it once `budget` elapses.
///
/// `Ok(None)` means the budget expired: the child was killed and reaped, and
/// whatever it printed is discarded. Stdin is null, as with
/// `Command::output`, so a child cannot block on a prompt nobody will answer.
///
/// The output readers run on their own threads, so a child that fills a pipe
/// cannot deadlock against the wait. On expiry the readers are detached, not
/// joined: a grandchild that inherited the pipes could otherwise hold the
/// caller past the deadline it was promised.
pub(crate) fn output_within(command: &mut Command, budget: Duration) -> io::Result<Option<Output>> {
    output_within_grouped(command, budget, false)
}

/// [`output_within`] for a child that starts processes which can outlive it
/// and keep writing (a `git fetch` leaves `index-pack` writing objects, a
/// `git push` leaves `pack-objects` and the remote helper sending): the
/// child leads a process group of its own where it can
/// ([`lead_own_process_group`]), and on expiry that whole group is stopped
/// ([`stop_deadline_child`]), not only the child.
pub(crate) fn output_within_own_group(
    command: &mut Command,
    budget: Duration,
) -> io::Result<Option<Output>> {
    output_within_grouped(command, budget, true)
}

fn output_within_grouped(
    command: &mut Command,
    budget: Duration,
    own_group: bool,
) -> io::Result<Option<Output>> {
    let _span = crate::phase_telemetry::subprocess_span(command);
    let deadline = Instant::now() + budget;
    let owned_group = own_group && lead_own_process_group(command);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (done_tx, done_rx) = mpsc::channel();
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("child stdout was not piped"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("child stderr was not piped"))?;
    let stdout_reader = spawn_reader(stdout, done_tx.clone());
    let stderr_reader = spawn_reader(stderr, done_tx);

    let mut open_streams = 2_u8;
    let mut exited = None;
    let mut waiting = ExitWait::default();
    let status = loop {
        if exited.is_none() {
            match poll_deadline_child(&mut child, owned_group, open_streams == 0) {
                Ok(status) => exited = status,
                Err(error) => {
                    crate::warn_unrecorded(
                        "stop a child whose exit could not be polled",
                        stop_deadline_child(&mut child, owned_group),
                    );
                    return Err(error);
                }
            }
        }
        if let (Some(status), 0) = (exited, open_streams) {
            break status;
        }
        let now = Instant::now();
        if now >= deadline {
            if exited.is_none() {
                crate::warn_unrecorded(
                    "stop a child past its deadline",
                    stop_deadline_child(&mut child, owned_group),
                );
            }
            return Ok(None);
        }
        let remaining = deadline - now;
        if open_streams == 0 {
            // Both pipes closed; exit follows almost at once. The channel is
            // disconnected by now, so it cannot be used to sleep on.
            waiting.pause(remaining.min(Duration::from_millis(1)));
            continue;
        }
        match done_rx.recv_timeout(remaining.min(POLL)) {
            Ok(()) => open_streams -= 1,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => open_streams = 0,
        }
    };
    Ok(Some(Output {
        status,
        stdout: join_reader(stdout_reader)?,
        stderr: join_reader(stderr_reader)?,
    }))
}
