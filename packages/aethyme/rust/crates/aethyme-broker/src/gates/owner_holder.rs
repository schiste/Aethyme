//! The recorded holder of a gate owner lock.

use super::*;

/// The last token of every complete owner-lock holder line this binary
/// writes. A line without it was cut short mid-write (or comes from an older
/// binary) and names no checkout.
const GATE_OWNER_HOLDER_END: &str = "end";

const GATE_OWNER_HOLDER_READ_LIMIT_BYTES: u64 = 4 * 1024;

/// The holder line a gate writes into each owner lock it takes:
/// `<worker> since=<ms> pid=<pid> start=<start|-> checkout=<hex> end`.
///
/// Older readers use only the first token and `since=`, so the added fields
/// are invisible to them. `pid` and `start` name the broker process holding
/// the lock, which lets a reader tell a current line from one a crashed
/// holder left behind; `checkout` is the canonical checkout the gate runs in.
pub(super) fn gate_owner_holder_record(
    worker_id: &str,
    since_ms: i64,
    checkout: Option<&Path>,
) -> String {
    let mut line = format!("{worker_id} since={since_ms}");
    if let Some(checkout) = checkout {
        let pid = std::process::id() as i32;
        let start = process_start_time(pid).map_or_else(|| "-".to_string(), |s| s.to_string());
        line.push_str(&format!(
            " pid={pid} start={start} checkout={} {GATE_OWNER_HOLDER_END}",
            encode_gate_checkout(checkout)
        ));
    }
    line
}

pub(super) fn read_gate_owner_holder(file: &std::fs::File) -> Option<String> {
    let mut text = String::new();
    file.take(GATE_OWNER_HOLDER_READ_LIMIT_BYTES)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

/// The session an owner-lock holder line's `s<session>-<gate>` worker names.
pub(super) fn gate_owner_holder_session(text: &str) -> Option<i64> {
    let worker = text.split_whitespace().next()?;
    let (session, _) = worker.strip_prefix('s')?.split_once('-')?;
    session.parse::<i64>().ok().filter(|session| *session > 0)
}

/// The checkout a held owner lock's holder line names, only when the line is
/// complete and its recorded holder process is still the one running under
/// that PID. A holder clears its line before releasing the lock, so a line
/// whose process is gone was left by a crash and may describe a different
/// run than the one now holding the lock: that is "owner unknown".
pub(super) fn verified_gate_owner_holder_checkout(text: &str) -> Option<PathBuf> {
    let fields = text.split_whitespace().collect::<Vec<_>>();
    if fields.last() != Some(&GATE_OWNER_HOLDER_END) {
        return None;
    }
    let field = |key: &str| {
        fields
            .iter()
            .filter_map(|field| field.strip_prefix(key))
            .collect::<Vec<_>>()
    };
    let (pids, starts, checkouts) = (field("pid="), field("start="), field("checkout="));
    let ([pid], [start], [checkout]) = (pids.as_slice(), starts.as_slice(), checkouts.as_slice())
    else {
        return None;
    };
    let pid = pid.parse::<i32>().ok().filter(|pid| *pid > 1)?;
    let start = start.parse::<u64>().ok()?;
    let checkout = decode_gate_checkout(checkout)?;
    (process_start_time(pid)? == start).then_some(checkout)
}
