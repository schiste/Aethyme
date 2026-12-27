//! Guards that time one removal check.

use super::*;

/// Counts one `kind` check when dropped, however the check ended.
pub(crate) struct CheckTimer {
    pub(super) kind: CheckKind,
    pub(super) started: Instant,
}

impl Drop for CheckTimer {
    fn drop(&mut self) {
        note_check(self.kind, self.started.elapsed());
    }
}

/// Start timing one `kind` check; it is counted when the timer is dropped.
pub(crate) fn check_timer(kind: CheckKind) -> CheckTimer {
    CheckTimer {
        kind,
        started: Instant::now(),
    }
}

/// Run `check` and count it as one `kind` check.
pub(crate) fn timed<T>(kind: CheckKind, check: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let value = check();
    note_check(kind, started.elapsed());
    value
}
