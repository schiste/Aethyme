//! Cleaning up after a failed child run.

use super::*;

impl Drop for ChildReaper {
    fn drop(&mut self) {
        if !self.reaped {
            crate::warn_unrecorded("stop and reap check-attr child", self.terminate());
        }
    }
}

pub(super) fn terminate_after_error(
    child: &mut ChildReaper,
    error: std::io::Error,
) -> std::io::Error {
    add_error_context(error, "reap check-attr child", child.terminate())
}

pub(super) fn join_writer(
    writer: std::thread::JoinHandle<std::io::Result<()>>,
) -> std::io::Result<()> {
    writer
        .join()
        .map_err(|_| std::io::Error::other("child stdin writer panicked"))?
}

pub(super) fn join_reader(
    reader: std::thread::JoinHandle<std::io::Result<Vec<u8>>>,
) -> std::io::Result<Vec<u8>> {
    reader
        .join()
        .map_err(|_| std::io::Error::other("child stdout reader panicked"))?
}
