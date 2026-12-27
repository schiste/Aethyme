//! How long a checkout's retirement waits for the JJ workspace lock.

use std::time::Duration;

/// How long the retirement lane waits for the workspace lock before it leaves
/// a checkout for its next pass. A registration holds the lock for a second
/// or two; an immediate give-up kept 174 closed checkouts in two days, each of
/// which every JJ export then had to open.
const JJ_RETIREMENT_LOCK_WAIT: Duration = Duration::from_secs(3);

/// How long retirement does not wait again after a wait in vain.
pub(super) const JJ_RETIREMENT_WAIT_PAUSE: Duration = Duration::from_secs(60);

/// How long retirement waits for the workspace lock, given how long ago this
/// process last waited in vain.
pub(super) fn retirement_lock_wait(since_vain_wait: Option<Duration>) -> Duration {
    if since_vain_wait.is_some_and(|since| since < JJ_RETIREMENT_WAIT_PAUSE) {
        Duration::ZERO
    } else {
        JJ_RETIREMENT_LOCK_WAIT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retirement_waits_again_a_minute_after_a_wait_in_vain() {
        assert_eq!(retirement_lock_wait(None), JJ_RETIREMENT_LOCK_WAIT);
        let pause = JJ_RETIREMENT_WAIT_PAUSE;
        assert_eq!(retirement_lock_wait(Some(pause / 2)), Duration::ZERO);
        assert_eq!(retirement_lock_wait(Some(pause)), JJ_RETIREMENT_LOCK_WAIT);
    }
}
