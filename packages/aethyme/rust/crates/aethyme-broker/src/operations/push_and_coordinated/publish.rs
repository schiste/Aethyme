//! Session and bookmark pushes.

use super::*;

impl Broker {
    /// As [`Self::run_coordinated_operation_at_with_wait`] for `broker push`
    /// of a session branch.
    ///
    /// `tip_check` names the pushed destination ref and a check of the tip
    /// the push's own under-lock `ls-remote` saw there. The check runs under
    /// the push lock, after that read and before Git runs; an `Err` resolves
    /// the operation unstarted and is returned as the refusal reason, so a
    /// push decided against a remote tip never runs against another one.
    /// When `default_ref` is given, the same read also reads it, reported as
    /// [`CoordinatedOperationReport::remote_default_observation`]. No extra
    /// network call: the read the push makes anyway carries one more pattern.
    pub(crate) fn run_coordinated_session_push(
        &mut self,
        request: CoordinatedCommand,
        cwd: &Path,
        queue_wait: QueueWait,
        default_ref: Option<&str>,
        tip_check: RemoteTipCheck<'_>,
    ) -> Result<CoordinatedOperationReport, BrokerOpError> {
        self.run_coordinated_operation_observing(
            request,
            cwd,
            queue_wait,
            || Ok(()),
            |_, _| Ok(None),
            default_ref,
            Some(tip_check),
            None,
        )
    }

    /// Publish the pinned train bookmark with JJ while using the existing
    /// Git push lane, pre-push checks and remote-outcome reconciliation.
    pub(crate) fn run_coordinated_jj_bookmark_push(
        &mut self,
        request: CoordinatedCommand,
        cwd: &Path,
        operation: &str,
        bookmark: &str,
        head: &str,
        default: (&str, &str),
    ) -> Result<CoordinatedOperationReport, BrokerOpError> {
        let (default_ref, gated_base) = default;
        self.run_coordinated_operation_observing(
            request,
            cwd,
            QueueWait::Seconds(60),
            || Ok(()),
            |_, _| Ok(None),
            Some(default_ref),
            None,
            Some(JjTransport::BookmarkPush {
                operation,
                bookmark,
                head,
                gated_base,
            }),
        )
    }
}
