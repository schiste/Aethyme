//! Waiting for a child's next output, or for its exit.
//!
//! The capture loops used to sleep a fixed time between reads. A pipe holds
//! at most 64 KiB, so a child with more to say stood still until the next
//! wake-up, and macOS stretches the timers of background-priority processes:
//! there a 1 ms sleep takes about 30 ms and a 10 ms one about 80 ms. A 2 MB
//! `git ls-files` took 2 s instead of 25 ms. Waiting on the pipe itself has
//! no such cost: the kernel wakes the reader when data or end-of-file is
//! there, and the timeout only bounds how late anything else is noticed.

use super::*;

#[cfg(unix)]
pub(super) use std::os::fd::AsRawFd as OutputPipe;
#[cfg(windows)]
pub(super) use std::os::windows::io::AsRawHandle as OutputPipe;
#[cfg(not(any(unix, windows)))]
pub(super) trait OutputPipe {}
#[cfg(not(any(unix, windows)))]
impl<T> OutputPipe for T {}

/// How long to keep checking for the exit without sleeping once the output
/// is closed. A child closes its pipes by exiting, so it is normally gone
/// within a millisecond; one that is not gets timed sleeps.
const EXIT_CHECK_WITHOUT_SLEEP: Duration = Duration::from_millis(5);

/// Pauses between two exit checks of one child whose output is closed.
#[derive(Default)]
pub(crate) struct ExitWait {
    since: Option<Instant>,
    slept: bool,
}

impl ExitWait {
    /// Let other threads run, or once [`EXIT_CHECK_WITHOUT_SLEEP`] has
    /// passed, sleep for `nap`. Counted once per child as
    /// `child_exit_wait_slept`.
    pub(crate) fn pause(&mut self, nap: Duration) {
        let since = *self.since.get_or_insert_with(Instant::now);
        if since.elapsed() < EXIT_CHECK_WITHOUT_SLEEP {
            std::thread::yield_now();
            return;
        }
        if !std::mem::replace(&mut self.slept, true) {
            crate::phase_telemetry::add("child_exit_wait_slept", Duration::ZERO);
        }
        std::thread::sleep(nap);
    }

    /// Wait until one of the `open` pipes has data or end-of-file, for at
    /// most `limit` and never past `deadline`. With no pipe left open only
    /// the exit is awaited: [`Self::pause`].
    pub(super) fn wait_for_output(
        &mut self,
        open: &[Option<&dyn OutputPipe>],
        limit: Duration,
        deadline: Instant,
    ) {
        let limit = limit.min(deadline.saturating_duration_since(Instant::now()));
        if limit.is_zero() {
            return;
        }
        if open.iter().all(Option::is_none) {
            self.pause(limit);
        } else if !pipes_ready_within(open, limit) {
            std::thread::sleep(limit);
        }
    }
}

#[cfg(all(unix, test))]
thread_local! {
    /// Waits on this thread that a pipe ended, rather than their time limit.
    static ENDED_BY_A_PIPE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Wait on the pipes themselves; `false` when that is not possible and the
/// caller has to sleep.
#[cfg(unix)]
fn pipes_ready_within(open: &[Option<&dyn OutputPipe>], limit: Duration) -> bool {
    let mut descriptors: Vec<libc::pollfd> = open
        .iter()
        .flatten()
        .map(|pipe| libc::pollfd {
            fd: pipe.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    let timeout = libc::c_int::try_from(limit.as_millis().max(1)).unwrap_or(libc::c_int::MAX);
    // SAFETY: the array outlives the call, its length is passed with it, and
    // every descriptor belongs to a pipe the caller keeps open.
    let ready = unsafe {
        libc::poll(
            descriptors.as_mut_ptr(),
            descriptors.len() as libc::nfds_t,
            timeout,
        )
    };
    if ready < 0 {
        return io::Error::last_os_error().kind() == io::ErrorKind::Interrupted;
    }
    #[cfg(test)]
    if ready > 0 {
        ENDED_BY_A_PIPE.with(|count| count.set(count.get() + 1));
    }
    // An invalid descriptor is reported at once, every time: sleep instead.
    descriptors
        .iter()
        .all(|descriptor| descriptor.revents & libc::POLLNVAL == 0)
}

#[cfg(not(unix))]
fn pipes_ready_within(_open: &[Option<&dyn OutputPipe>], _limit: Duration) -> bool {
    false
}

#[cfg(all(unix, test))]
mod tests {
    use super::*;

    /// Slept through only if neither data nor end-of-file ends the wait.
    const LONG: Duration = Duration::from_secs(5);
    const OUTPUT_BYTES: usize = 8 * 1024 * 1024;

    fn writes_much() -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", &format!("head -c {OUTPUT_BYTES} /dev/zero")]);
        command
    }

    /// Reads everything once; how many of its waits a pipe ended.
    fn waits_ended_by_a_pipe(read: impl FnOnce() -> usize) -> usize {
        let before = ENDED_BY_A_PIPE.with(std::cell::Cell::get);
        assert_eq!(read(), OUTPUT_BYTES);
        ENDED_BY_A_PIPE.with(std::cell::Cell::get) - before
    }

    fn stdout_len(output: LimitedOutput) -> usize {
        match output {
            LimitedOutput::Completed(output) => output.stdout.len(),
            other => panic!("the child finishes: {other:?}"),
        }
    }

    /// Every reader is woken by the pipe. Counted, not timed: a busy Intel Mac
    /// took 81 to 156 ms for what an idle machine reads in 5 to 20 ms, as long
    /// as sleeping 10 ms per empty pipe takes elsewhere.
    #[test]
    fn long_output_is_read_without_a_sleep_per_full_pipe() {
        let budget = Duration::from_secs(60);
        let limit = OUTPUT_BYTES + 1;
        let grouped = waits_ended_by_a_pipe(|| {
            stdout_len(output_limited_in_owned_group(&mut writes_much(), budget, limit).unwrap())
        });
        let streamed = waits_ended_by_a_pipe(|| {
            let mut sink = Vec::new();
            stream_stdout_to_writer_limited_in_owned_group(
                &mut writes_much(),
                budget,
                limit as u64,
                64,
                &mut sink,
            )
            .unwrap();
            sink.len()
        });
        let captured = waits_ended_by_a_pipe(|| {
            stdout_len(output_limited(&mut writes_much(), budget, limit).unwrap())
        });
        assert!(
            grouped > 0 && streamed > 0 && captured > 0,
            "owned group {grouped}, streamed {streamed}, captured {captured}"
        );
    }

    /// Data and end-of-file end the wait at once, and a silent pipe is
    /// waited for no longer than asked.
    #[test]
    fn the_wait_ends_on_data_and_on_end_of_file() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "read line; printf data; read line"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = child.stdout.take().unwrap();
        let far = Instant::now() + Duration::from_secs(600);
        let mut waiting = ExitWait::default();

        let started = Instant::now();
        waiting.wait_for_output(&[Some(&output)], Duration::from_millis(30), far);
        assert!(started.elapsed() >= Duration::from_millis(25), "silent");

        let started = Instant::now();
        input.write_all(b"go\n").unwrap();
        waiting.wait_for_output(&[Some(&output)], LONG, far);
        let mut data = [0_u8; 4];
        output.read_exact(&mut data).unwrap();
        assert_eq!(&data, b"data");

        drop(input);
        waiting.wait_for_output(&[None, Some(&output)], LONG, far);
        assert_eq!(output.read(&mut data).unwrap(), 0);
        assert!(started.elapsed() < LONG);
        child.wait().unwrap();
    }

    /// An exit that follows the closed output is seen without a sleep; a
    /// child that stays gets timed sleeps, counted once.
    #[test]
    fn only_a_child_that_outlives_its_output_costs_a_sleep() {
        let recorder = crate::phase_telemetry::Recorder::default();
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let slept = || recorder.totals().1.get("child_exit_wait_slept").copied();
        let mut waiting = ExitWait::default();
        waiting.pause(Duration::from_secs(600));
        assert_eq!(slept(), None);
        std::thread::sleep(EXIT_CHECK_WITHOUT_SLEEP);
        waiting.pause(Duration::from_millis(1));
        waiting.pause(Duration::from_millis(1));
        assert_eq!(slept(), Some(1));
    }
}
