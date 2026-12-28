//! Running a command and observing its output.

use super::*;

#[derive(Debug)]
pub(crate) struct CapturedOutput {
    pub(crate) status: std::process::ExitStatus,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
    pub(crate) stdout_truncated: bool,
    pub(crate) stderr_truncated: bool,
}

/// Run a child and drain its output, or time out at the admission deadline.
///
/// The output readers run concurrently with the child. Apart from avoiding a
/// pipe-capacity deadlock, that gives the operation heartbeat a meaningful
/// progress signal while a provider is still working. A child that is still
/// running is killed and reaped on timeout; readers held by its descendants are
/// detached rather than allowed to extend the caller's deadline.
pub(super) fn output_within(
    command: Command,
    deadline: AdmissionDeadline,
    repository: &str,
    stage: &str,
    heartbeat: Option<&OperationHeartbeat>,
) -> Result<CapturedOutput, BrokerOpError> {
    output_within_capture_limit(
        command,
        deadline,
        repository,
        stage,
        heartbeat,
        MAX_COORDINATED_OUTPUT_BYTES,
    )
}

#[derive(Clone, Debug)]
pub(super) struct ProviderObservation {
    pub(super) pid: u32,
    pub(super) identity: Option<crate::file_lock::artifact_use::ProcessStartIdentity>,
    // Only the owner of the actual Child handle may produce this witness.
    // A PID probe or disappearance is never converted into an exit result.
    pub(super) exit: Option<(bool, Option<i32>)>,
}

pub(super) fn output_within_capture_limit(
    command: Command,
    deadline: AdmissionDeadline,
    repository: &str,
    stage: &str,
    heartbeat: Option<&OperationHeartbeat>,
    capture_limit: usize,
) -> Result<CapturedOutput, BrokerOpError> {
    output_within_observed(
        command,
        deadline,
        repository,
        stage,
        heartbeat,
        capture_limit,
        None,
    )
}

pub(super) fn output_within_observed(
    mut command: Command,
    deadline: AdmissionDeadline,
    repository: &str,
    stage: &str,
    heartbeat: Option<&OperationHeartbeat>,
    capture_limit: usize,
    mut observer: Option<&mut dyn FnMut(ProviderObservation)>,
) -> Result<CapturedOutput, BrokerOpError> {
    // The provider (`gh` as much as Git) is a child of this command: time it
    // as one, so its wall time is child work and not unattributed.
    let _child = crate::phase_telemetry::subprocess_span(&command);
    // The provider leads a process group of its own where it can, so the
    // deadline stops every process it started (a push's `pack-objects`,
    // remote helper and `ssh`, a fetch's `index-pack`, a hook's children),
    // not only the provider: killing Git alone left those sending.
    let owned_group = crate::bounded_output::lead_own_process_group(&mut command);
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| BrokerOpError::OperationIo {
            path: PathBuf::from("git"),
            source,
        })?;
    let mut observation = ProviderObservation {
        pid: child.id(),
        identity: None,
        exit: None,
    };
    if observer.is_some() {
        // SAFETY: getpgid only reads kernel process metadata for this child.
        let group = unsafe { libc::getpgid(child.id() as i32) };
        observation.identity =
            crate::file_lock::artifact_use::ProcessStartIdentity::capture(child.id() as i32, group)
                .ok();
        if let Some(observer) = observer.as_mut() {
            observer(observation.clone());
        }
    }
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| BrokerOpError::OperationIo {
            path: PathBuf::from("git"),
            source: std::io::Error::other("child stdout was not piped"),
        })?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| BrokerOpError::OperationIo {
            path: PathBuf::from("git"),
            source: std::io::Error::other("child stderr was not piped"),
        })?;
    let stdout_state = heartbeat.map(|heartbeat| Arc::clone(&heartbeat.state));
    let stderr_state = heartbeat.map(|heartbeat| Arc::clone(&heartbeat.state));
    let stdout_capture = Arc::new(Mutex::new(OutputCaptureState::new(capture_limit)));
    let stderr_capture = Arc::new(Mutex::new(OutputCaptureState::new(capture_limit)));
    let (reader_done_tx, reader_done_rx) = mpsc::channel();
    let stdout_reader = spawn_output_reader(
        stdout,
        Arc::clone(&stdout_capture),
        stdout_state,
        "provider stdout",
        reader_done_tx.clone(),
    );
    let stderr_reader = spawn_output_reader(
        stderr,
        Arc::clone(&stderr_capture),
        stderr_state,
        "provider stderr",
        reader_done_tx,
    );

    let mut open_readers: usize = 2;
    let mut exited = None;
    let mut waiting = crate::bounded_output::ExitWait::default();
    let status = loop {
        if deadline.expired() {
            discard_output_capture(&stdout_capture);
            discard_output_capture(&stderr_capture);
            // Stop and reap the provider unless it was already reaped, with
            // its whole process group when it leads one (an exited leader is
            // left unreaped until its output closes, so its group can still be
            // signalled here). A descendant outside that group may still hold
            // an inherited output pipe; stop waiting for that pipe at the same
            // deadline without killing a process tree that is not ours.
            if exited.is_none()
                && let Ok(status) =
                    crate::bounded_output::stop_deadline_child(&mut child, owned_group)
            {
                observation.exit = Some((status.success(), status.code()));
                if let Some(observer) = observer.as_mut() {
                    observer(observation.clone());
                }
            }
            // Detached readers end when their inherited descriptors close.
            drop(stdout_reader);
            drop(stderr_reader);
            return Err(BrokerOpError::AdmissionTimedOut {
                repository: repository.into(),
                stage: stage.into(),
                budget: deadline.budget_label(),
            });
        }
        if exited.is_none() {
            match crate::bounded_output::poll_deadline_child(
                &mut child,
                owned_group,
                open_readers == 0,
            ) {
                Ok(Some(status)) => {
                    observation.exit = Some((status.success(), status.code()));
                    if let Some(observer) = observer.as_mut() {
                        observer(observation.clone());
                    }
                    exited = Some(status);
                }
                Ok(None) => {}
                Err(source) => {
                    discard_output_capture(&stdout_capture);
                    discard_output_capture(&stderr_capture);
                    crate::warn_unrecorded(
                        "stop a provider whose exit could not be polled",
                        crate::bounded_output::stop_deadline_child(&mut child, owned_group),
                    );
                    drop(stdout_reader);
                    drop(stderr_reader);
                    return Err(BrokerOpError::OperationIo {
                        path: PathBuf::from("git"),
                        source,
                    });
                }
            }
        }
        if open_readers == 0
            && let Some(status) = exited.as_ref()
        {
            break *status;
        }
        let poll = deadline
            .remaining()
            .map_or(ADMISSION_POLL_INTERVAL, |remaining| {
                remaining.min(ADMISSION_POLL_INTERVAL)
            });
        if open_readers == 0 {
            waiting.pause(poll);
            continue;
        }
        match reader_done_rx.recv_timeout(poll) {
            Ok(()) => open_readers = open_readers.saturating_sub(1),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => open_readers = 0,
        }
    };
    if let Err(error) = join_output_reader(stdout_reader) {
        discard_output_capture(&stdout_capture);
        discard_output_capture(&stderr_capture);
        return Err(error);
    }
    if let Err(error) = join_output_reader(stderr_reader) {
        discard_output_capture(&stdout_capture);
        discard_output_capture(&stderr_capture);
        return Err(error);
    }
    let (stdout, stdout_truncated) = finish_output_capture(&stdout_capture);
    let (stderr, stderr_truncated) = finish_output_capture(&stderr_capture);
    Ok(CapturedOutput {
        status,
        stdout,
        stderr,
        stdout_truncated,
        stderr_truncated,
    })
}
