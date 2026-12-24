//! Recording who holds the lifecycle lock.

use super::*;

/// The command holding the claim, for the first words of its arguments: `broker
/// start`, never the free text or paths that follow them.
pub(super) fn lifecycle_operation() -> String {
    std::env::args()
        .skip(1)
        .take_while(|word| !word.starts_with('-') && !word.contains(['/', '\\']))
        .take(4)
        .collect::<Vec<_>>()
        .join(" ")
}

/// The session this command names with `--session <id>`, if any: digits only,
/// so nothing else from the command line reaches the record.
fn lifecycle_session_argument() -> Option<String> {
    let digits = |value: &str| {
        (!value.is_empty() && value.chars().all(|c| c.is_ascii_digit())).then(|| value.to_owned())
    };
    let mut args = std::env::args().skip(1);
    while let Some(argument) = args.next() {
        if argument == "--" {
            break;
        }
        if argument == "--session" {
            return args.next().as_deref().and_then(digits);
        }
        if let Some(value) = argument.strip_prefix("--session=") {
            return digits(value);
        }
    }
    None
}

/// Say who holds the claim, for the next waiter. Telemetry only: a failed write
/// must not fail the operation that already owns the lock, and the waiter reports
/// an unidentified holder. `operation=` stays last: it runs to the end of the
/// line.
pub(super) fn record_lifecycle_holder(lock: &ExclusiveFileLock, kind: LifecycleClaimKind) {
    crate::warn_unrecorded(
        "record the worktree lifecycle lock holder",
        lock.record_holder(&format!(
            "pid={} since_ms={} kind={} session={} operation={}",
            std::process::id(),
            crate::clock::epoch_ms(),
            kind.as_str(),
            lifecycle_session_argument().unwrap_or_else(|| "-".into()),
            lifecycle_operation()
        )),
    );
}

/// The fields a lock file's holder record carries; `None` when it has none.
pub(super) struct LifecycleHolderRecord {
    pub(in super::super) pid: i64,
    pub(in super::super) since_ms: i64,
    pub(in super::super) kind: Option<String>,
    pub(in super::super) session: Option<String>,
    pub(in super::super) operation: Option<String>,
}

pub(super) fn read_lifecycle_holder(path: &Path) -> Option<LifecycleHolderRecord> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let (head, operation) = match text.split_once("operation=") {
        Some((head, operation)) => (head, Some(operation.trim())),
        None => (text.as_str(), None),
    };
    let field = |name: &str| {
        head.split_whitespace()
            .find_map(|word| word.strip_prefix(name))
            .map(str::to_owned)
    };
    Some(LifecycleHolderRecord {
        pid: field("pid=")?.parse().ok()?,
        since_ms: field("since_ms=")?.parse().ok()?,
        kind: field("kind="),
        session: field("session=").filter(|session| session != "-"),
        operation: operation
            .filter(|operation| !operation.is_empty())
            .map(str::to_owned),
    })
}
