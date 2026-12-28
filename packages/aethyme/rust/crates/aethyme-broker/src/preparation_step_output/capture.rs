//! Capturing and forwarding output.

use super::*;

/// One step's captured streams.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct StepOutput {
    pub(crate) stdout: Vec<u8>,
    pub(crate) stdout_truncated: bool,
    pub(crate) stderr: Vec<u8>,
    pub(crate) stderr_truncated: bool,
}

/// The broker's side of a step's captured streams.
pub(crate) struct Capture {
    pub(super) stdout: Arc<Mutex<Tail>>,
    pub(super) stderr: Arc<Mutex<Tail>>,
    pub(super) drained: mpsc::Receiver<()>,
    pub(super) readers: usize,
}

/// The pipe ends a supervised step writes to.
pub(crate) struct CaptureEnds {
    pub(crate) stdout: std::process::Stdio,
    pub(crate) stderr: std::process::Stdio,
}

/// The broker stream a step's stream is forwarded to.
#[derive(Clone, Copy)]
pub(crate) enum Forward {
    Stdout,
    Stderr,
}

/// Open both pipes and start forwarding them, the step's stdout to
/// `stdout_to` and its stderr to stderr.
pub(crate) fn start(stdout_to: Forward) -> std::io::Result<(Capture, CaptureEnds)> {
    let (stdout_reader, stdout_writer) = std::io::pipe()?;
    let (stderr_reader, stderr_writer) = std::io::pipe()?;
    let stdout = Arc::new(Mutex::new(Tail::new(TAIL_BYTES)));
    let stderr = Arc::new(Mutex::new(Tail::new(TAIL_BYTES)));
    let (sender, drained) = mpsc::channel();
    let mut readers = 0;
    for (reader, tail, forward) in [
        (stdout_reader, Arc::clone(&stdout), stdout_to),
        (stderr_reader, Arc::clone(&stderr), Forward::Stderr),
    ] {
        let sender = sender.clone();
        std::thread::Builder::new()
            .name("prepare-step-output".into())
            .spawn(move || forward_stream(reader, &tail, forward, &sender))?;
        readers += 1;
    }
    Ok((
        Capture {
            stdout,
            stderr,
            drained,
            readers,
        },
        CaptureEnds {
            stdout: stdout_writer.into(),
            stderr: stderr_writer.into(),
        },
    ))
}

fn forward_stream(
    mut reader: std::io::PipeReader,
    tail: &Mutex<Tail>,
    forward: Forward,
    drained: &mpsc::Sender<()>,
) {
    let mut buffer = [0_u8; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                let chunk = &buffer[..read];
                // Forwarding is what the inherited descriptor used to do; a
                // closed terminal must not stop the capture or the step.
                match forward {
                    Forward::Stdout => std::io::stdout().write_all(chunk).ok(),
                    Forward::Stderr => std::io::stderr().write_all(chunk).ok(),
                };
                if let Ok(mut tail) = tail.lock() {
                    tail.push(chunk);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    // The receiver may have stopped waiting after its grace period.
    drained.send(()).ok();
}

impl Capture {
    /// The tails once both streams ended, or after [`DRAIN_GRACE`].
    pub(crate) fn finish(self) -> StepOutput {
        let deadline = Instant::now() + DRAIN_GRACE;
        for _ in 0..self.readers {
            let left = deadline.saturating_duration_since(Instant::now());
            if self.drained.recv_timeout(left).is_err() {
                crate::phase_telemetry::add(
                    "preparation_step_output_drain_timed_out",
                    Duration::ZERO,
                );
                break;
            }
        }
        let snapshot = |tail: &Mutex<Tail>| {
            tail.lock()
                .map(|tail| (tail.contents(), tail.truncated()))
                .unwrap_or_default()
        };
        let (stdout, stdout_truncated) = snapshot(&self.stdout);
        let (stderr, stderr_truncated) = snapshot(&self.stderr);
        StepOutput {
            stdout,
            stdout_truncated,
            stderr,
            stderr_truncated,
        }
    }
}
