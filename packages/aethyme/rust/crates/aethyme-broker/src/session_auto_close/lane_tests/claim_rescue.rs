//! A session closed by somebody else while a pass is judging it.

use super::*;

use crate::broker::AbandonedSessionCloseOutcome as Outcome;
use crate::broker::AbandonmentKeepReason as Reason;

/// Closed between the first look and the operation claim, a session that would
/// otherwise be rescued and closed is left entirely to whoever closed it.
#[test]
fn a_session_closed_before_the_claim_is_not_rescued_or_closed_by_this_pass() {
    let (_owner, _storage, mut broker, origin) = rescue_fixture(3);
    let recorder = crate::phase_telemetry::Recorder::default();
    let _installed = crate::phase_telemetry::install(recorder.clone());
    let (session, worktree) = session(&mut broker, "closed under the pass", false);
    let head = git_out(&worktree, &["rev-parse", "HEAD"]);
    quiet(&mut broker, &session, 80);
    let database = broker.store_ref().db_path().to_path_buf();
    let id = session.id;
    crate::broker::UNDER_OPERATION_CLAIM.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || {
            rusqlite::Connection::open(&database)
                .unwrap()
                .execute(
                    "UPDATE sessions SET status = 'cleaned', cleanup_state = 'closed', \
                     closed_at = 1 WHERE id = ?1",
                    [id],
                )
                .unwrap();
        }));
    });

    let mut table = crate::session_holder::RecordedHolderProcessTable::default();
    let outcome = close_abandoned_directly(&mut broker, &session, &mut table);
    crate::broker::UNDER_OPERATION_CLAIM.with(|hook| *hook.borrow_mut() = None);

    assert!(
        remote_refs(&origin, "refs/aethyme").is_empty(),
        "a closed session's work was pushed"
    );
    assert_eq!(phase_count(&recorder, "session_rescue_pushed"), 0);
    assert_eq!(outcome, Outcome::Changed);
    assert_eq!(table.keep_reason(), Some(Reason::Changed));
    assert!(
        broker
            .store_ref()
            .latest_session_abandoned_event(session.id)
            .unwrap()
            .is_none()
    );
    assert_eq!(git_out(&worktree, &["rev-parse", "HEAD"]), head);
}
