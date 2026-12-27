//! Running a submit with its capture.

use super::*;

/// Submit `session`, capturing it as `[collaboration]` asks.
///
/// The capture and the submit agree on one base and one commit:
/// - **Required:** integration is refreshed and the submission base read
///   first, exactly as submit does; that base and the head are captured;
///   then [`crate::Broker::submit_expecting_head`] refuses with
///   `CapturedHeadMoved` before any queue entry if the session moved.
/// - **Advisory:** nothing runs before the submit. The returned
///   [`CaptureStep::Pending`] captures the head the submit pinned against the
///   base it verified against.
pub(crate) fn submit(
    broker: &mut crate::Broker,
    session: i64,
    cache: crate::CachePolicy,
) -> Result<CaptureSubmit, crate::BrokerOpError> {
    submit_with(broker, session, cache, None, None, &mut || {})
}

pub(crate) fn submit_queued(
    broker: &mut crate::Broker,
    session: i64,
    cache: crate::CachePolicy,
    coordinator: i64,
) -> Result<CaptureSubmit, crate::BrokerOpError> {
    submit_with(broker, session, cache, Some(coordinator), None, &mut || {})
}

/// Submit with the store opener injected, and `between` run after the
/// capture inputs are read and before the submit pins its head, so a test
/// can move the session there.
pub(super) fn submit_with(
    broker: &mut crate::Broker,
    session: i64,
    cache: crate::CachePolicy,
    coordinator: Option<i64>,
    open: Option<&mut OpenStore<'_>>,
    between: &mut dyn FnMut(),
) -> Result<CaptureSubmit, crate::BrokerOpError> {
    let Some(capture) = SubmitCapture::prepare(broker, session) else {
        let outcome = broker.submit_for_queue(session, cache, None, coordinator)?;
        return Ok(CaptureSubmit::Submitted {
            outcome: Box::new(outcome),
            capture: None,
        });
    };
    if !capture.required {
        between();
        let outcome = broker.submit_for_queue(session, cache, None, coordinator)?;
        let base = outcome
            .verified_against
            .as_ref()
            .map(|base| base.commit.clone())
            .unwrap_or_else(|| outcome.entry.base_commit.clone());
        let head = outcome.entry.head_commit.clone();
        return Ok(CaptureSubmit::Submitted {
            outcome: Box::new(outcome),
            capture: Some(CaptureStep::Pending(AdvisoryCapture {
                capture,
                base,
                head,
            })),
        });
    }
    // Raise the compatibility floor before capturing, so no pre-#660 binary
    // can submit to this repository uncaptured from here on.
    let config = crate::merge::repository_config_with_source(broker.main_root());
    broker.collaboration_fence_state(crate::broker::FenceTrigger::Config(config.as_ref()));
    let main_root = broker.main_root().to_path_buf();
    let worktree = capture.worktree().map(Path::to_path_buf);
    let known = known_paths(&main_root, worktree.as_deref());
    let report = match &capture.prepared {
        Err(report) => report.clone(),
        Ok(prepared) => {
            // The base submit will verify against, read the way submit reads
            // it.
            let base = broker.submission_base()?.commit;
            let head = prepared.head.clone();
            match open {
                Some(open) => capture.run(&base, &head, true, open),
                None => capture.run(&base, &head, true, &mut |project| {
                    broker.collaboration_store(project)
                }),
            }
        }
    }
    .without_paths(&known);
    let Some(head) = report
        .acknowledged()
        .then(|| report.result_commit.clone())
        .flatten()
    else {
        return Ok(CaptureSubmit::Refused(report));
    };
    between();
    match broker.submit_for_queue(session, cache, Some(&head), coordinator) {
        Ok(outcome) => Ok(CaptureSubmit::Submitted {
            outcome: Box::new(outcome),
            capture: Some(CaptureStep::Done(report)),
        }),
        Err(error @ crate::BrokerOpError::CapturedHeadMoved { .. }) => {
            Ok(CaptureSubmit::HeadMoved { report, error })
        }
        Err(error) => Err(error),
    }
}
