//! Timing from a Git transfer trace.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RemoteContactEvidence {
    pub(super) remote_contact: &'static str,
    pub(super) remote_write_contact: &'static str,
    pub(super) remote_not_contacted: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct GitTransferTrace {
    pub(super) pre_push_hook: bool,
    pub(super) pre_push_hook_failed: bool,
    pub(super) remote_transport: bool,
    /// When the top-level `git push` finished reading the remote's refs, in
    /// ms since that process started: the point where Git runs `pre-push`.
    /// Telemetry only.
    pub(super) remote_refs_read_ms: Option<u64>,
    /// When the top-level `git push` started its pre-push hook, in ms since
    /// that process started. Telemetry only.
    pub(super) pre_push_hook_started_ms: Option<u64>,
    /// How long that hook ran, in ms. Telemetry only.
    pub(super) pre_push_hook_ms: Option<u64>,
    /// The top-level `git push` started a child Git itself classes as the
    /// `pre-push` hook (`child_class` `hook` with `hook_name` `pre-push`, or
    /// an `argv[0]` whose file name is `pre-push`), not merely a child whose
    /// command line mentions it (a remote URL can).
    pub(super) top_level_pre_push_hook_child: bool,
    /// The top-level `git push` entered its `transport_push/get_refs_list`
    /// region: it began asking a remote for its refs.
    pub(super) remote_refs_list_started: bool,
    /// The top-level `git push` left that region at least once: some remote
    /// answered with its refs, after which Git may send ref updates.
    pub(super) remote_refs_list_finished: bool,
    /// The top-level `git push` entered `transport_push/push_refs`, the
    /// region that sends ref updates.
    pub(super) push_refs_started: bool,
    /// The top-level process's own exit status, from its `exit` or `atexit`
    /// event. `None` when the trace does not show the process ending.
    pub(super) exit_code: Option<i64>,
}

/// Trace2 seconds (`t_abs`, `t_rel`) as whole microseconds.
pub(super) fn trace2_us(value: Option<&serde_json::Value>) -> Option<u64> {
    let seconds = value?.as_f64()?;
    (seconds.is_finite() && seconds >= 0.0).then(|| (seconds * 1_000_000.0).round() as u64)
}

pub(super) const MICROS_PER_DAY: i64 = 86_400_000_000;

/// A Trace2 `time` field (`2026-11-12T21:33:06.477074Z`, always UTC) as
/// microseconds since that day's midnight. Differences between two of these
/// are taken modulo one day, which is exact for any push shorter than a day.
pub(super) fn trace2_time_of_day_us(value: Option<&serde_json::Value>) -> Option<i64> {
    let clock = value?.as_str()?.split_once('T')?.1.strip_suffix('Z')?;
    let (hms, fraction) = clock.split_once('.').unwrap_or((clock, ""));
    let mut parts = hms.split(':').map(|part| part.parse::<i64>().ok());
    let (hours, minutes, seconds) = (parts.next()??, parts.next()??, parts.next()??);
    if parts.next().is_some() || fraction.len() > 9 || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let micros = format!("{fraction:0<6}")[..6].parse::<i64>().ok()?;
    Some(((hours * 60 + minutes) * 60 + seconds) * 1_000_000 + micros)
}

/// Split a push process's wall time at its pre-push hook: before it (Git
/// connecting and reading the remote's refs), the hook itself, and after it
/// (sending the pack and the remote updating the ref). A push that ran no
/// hook (none installed, or hooks ran outside the lock) splits at the end of
/// the ref read with a zero hook. `None` when the trace shows neither point.
pub(super) fn push_process_split(
    trace: &GitTransferTrace,
    process: std::time::Duration,
) -> Option<[(&'static str, std::time::Duration); 3]> {
    let (before, hook) = match trace.pre_push_hook_started_ms {
        Some(started) => (started, trace.pre_push_hook_ms?),
        None if !trace.pre_push_hook => (trace.remote_refs_read_ms?, 0),
        None => return None,
    };
    let before = std::time::Duration::from_millis(before);
    let hook = std::time::Duration::from_millis(hook);
    Some([
        ("push_git_process_before_hook", before),
        ("push_git_process_hook", hook),
        (
            "push_git_process_after_hook",
            process.saturating_sub(before).saturating_sub(hook),
        ),
    ])
}

/// Attribute the stopped process without treating an incomplete trace as proof
/// that a remote write did or did not happen.
pub(super) fn push_timeout_timing(
    trace: &GitTransferTrace,
    elapsed: Duration,
) -> serde_json::Value {
    let stage = if trace.push_refs_started {
        "transfer"
    } else if trace.pre_push_hook_started_ms.is_some() && trace.pre_push_hook_ms.is_none() {
        "pre_push_hook"
    } else if trace.remote_refs_list_started && !trace.remote_refs_list_finished {
        "remote_ref_listing"
    } else {
        "unknown"
    };
    let before = trace
        .pre_push_hook_started_ms
        .or(trace.remote_refs_read_ms)
        .map(Duration::from_millis)
        .filter(|before| *before <= elapsed);
    let mut timing = json!({ "stage": stage, "process_ms": elapsed.as_millis() });
    if let Some(before) = before {
        timing["before_hook_ms"] = json!(before.as_millis());
        if stage == "pre_push_hook" {
            timing["hook_elapsed_ms"] = json!((elapsed - before).as_millis());
        }
    }
    if let Some([_, (_, hook), (_, after)]) = push_process_split(trace, elapsed) {
        timing["hook_ms"] = json!(hook.as_millis());
        if stage == "transfer" {
            timing["after_hook_ms"] = json!(after.as_millis());
        }
    }
    timing
}
