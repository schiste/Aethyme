//! Bounded output from an owned process group.

use super::*;

/// Run a short-lived profile probe in a process group owned by this call.
///
/// Unlike [`output_limited`], this path also stops cooperative descendants
/// before releasing the unreaped leader that anchors the process-group ID.
/// Descendants that leave the group are outside this cleanup guarantee.
#[cfg(unix)]
pub(crate) fn output_limited_in_owned_group(
    command: &mut Command,
    budget: Duration,
    max_stream_bytes: usize,
) -> io::Result<LimitedOutput> {
    output_limited_in_owned_group_until(
        command,
        budget,
        max_stream_bytes,
        &mut || false,
        &mut PartialOutput::default(),
    )
    .map(|outcome| outcome.unwrap_or(LimitedOutput::Deadline))
}

/// What a stopped child had printed before it was stopped.
#[derive(Debug, Default)]
pub(crate) struct PartialOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// [`output_limited_in_owned_group`] that also stops the whole group when
/// `stop` says so, polled about once a second. `Ok(None)` means it stopped.
/// When the deadline or `stop` ends the child, whatever it had printed is
/// left in `partial`, so a killed run still leaves its output to read.
#[cfg(unix)]
pub(crate) fn output_limited_in_owned_group_until(
    command: &mut Command,
    budget: Duration,
    max_stream_bytes: usize,
    stop: &mut dyn FnMut() -> bool,
    partial: &mut PartialOutput,
) -> io::Result<Option<LimitedOutput>> {
    Ok(
        match owned_group_capture(
            command,
            budget,
            max_stream_bytes,
            stop,
            &mut |_: &[u8]| false,
            partial,
        )? {
            OwnedGroupEnd::Output(output) => Some(output),
            OwnedGroupEnd::Stopped | OwnedGroupEnd::Matched(_) => None,
        },
    )
}

/// How an owned-group capture with an early-stop predicate ended.
#[derive(Debug)]
pub(crate) enum OwnedGroupEnd {
    /// The child finished, hit the deadline or the output limit.
    Output(LimitedOutput),
    /// The caller's `stop` ended it.
    Stopped,
    /// `matched` accepted the stdout read so far (carried here); the whole
    /// group was stopped without waiting for the rest.
    Matched(Vec<u8>),
}

/// [`output_limited_in_owned_group`] that stops the whole group as soon as
/// `matched` accepts the stdout printed so far, so a caller that needs only
/// the first record of a long listing does not wait for the rest. The
/// spawn-lock wait counts against `budget`.
#[cfg(unix)]
pub(crate) fn output_limited_in_owned_group_until_matched(
    command: &mut Command,
    budget: Duration,
    max_stream_bytes: usize,
    matched: &mut dyn FnMut(&[u8]) -> bool,
) -> io::Result<OwnedGroupEnd> {
    owned_group_capture(
        command,
        budget,
        max_stream_bytes,
        &mut || false,
        matched,
        &mut PartialOutput::default(),
    )
}
