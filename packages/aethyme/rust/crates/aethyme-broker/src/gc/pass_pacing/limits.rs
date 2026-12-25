//! Keys and windows of pass pacing.

use super::*;

/// Broker meta key holding the last unattended pass's summary.
pub(in super::super) const LAST_PASS_KEY: &str = "gc.unattended_pass.last";

/// Broker meta key a closed session or a trash entry bumps (epoch ms): new
/// work for the retirement lane that the cleanup revisions do not show.
pub(crate) const WORK_SIGNAL_KEY: &str = "gc.unattended_pass.work_signal_ms";

/// Environment variable carrying the admission's trigger names (comma
/// separated) to the worker, so its metrics row says why it ran.
pub(in super::super) const TRIGGER_ENV: &str = "AETHYME_GC_PASS_TRIGGER";

/// Window after a pass that removed, moved or queued something: work likely
/// continues, so the next pass is soon.
pub(in super::super) const ACTED_WINDOW_MS: i64 = 30_000;

/// Window after a pass that changed nothing and saw nothing new.
pub(in super::super) const IDLE_WINDOW_MS: i64 = 180_000;
