//! Output reader threads.

use super::*;

pub(super) fn spawn_output_reader<R>(
    mut reader: R,
    capture: Arc<Mutex<OutputCaptureState>>,
    state: Option<Arc<Mutex<OperationHeartbeatState>>>,
    stream: &'static str,
    done: mpsc::Sender<()>,
) -> JoinHandle<std::io::Result<()>>
where
    R: Read + Send + 'static,
{
    thread::spawn(move || {
        let result = (|| -> std::io::Result<()> {
            let mut buffer = [0u8; 8 * 1024];
            loop {
                let read = reader.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                {
                    let mut capture = capture
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    capture.append(&buffer[..read]);
                }
                if let Some(state) = &state
                    && let Ok(mut state) = state.lock()
                {
                    state.progress = format!("{stream} output received");
                    state.last_progress_at = unix_now_ms();
                    state.output_bytes = state.output_bytes.saturating_add(read as u64);
                }
            }
            Ok(())
        })();
        // A timeout or another reader error drops the receiver; this notification
        // is only needed while the caller is waiting for pipe EOF.
        let _completion = done.send(());
        result
    })
}

pub(super) fn discard_output_capture(capture: &Arc<Mutex<OutputCaptureState>>) {
    let mut capture = capture
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    capture.discard();
}

pub(super) fn finish_output_capture(capture: &Arc<Mutex<OutputCaptureState>>) -> (Vec<u8>, bool) {
    let mut capture = capture
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let truncated = capture.truncated;
    (std::mem::take(&mut capture.bytes), truncated)
}

pub(super) fn join_output_reader(
    reader: JoinHandle<std::io::Result<()>>,
) -> Result<(), BrokerOpError> {
    match reader.join() {
        Ok(Ok(())) => Ok(()),
        Ok(Err(source)) => Err(BrokerOpError::OperationIo {
            path: PathBuf::from("git"),
            source,
        }),
        Err(_) => Err(BrokerOpError::OperationIo {
            path: PathBuf::from("git"),
            source: std::io::Error::other("child output reader panicked"),
        }),
    }
}
