//! The GC plan shared between callers.

use super::*;

#[cfg(unix)]
pub(super) fn run_shared_gc_plan(
    parsed: &Parsed,
    directory: &Path,
    key: &str,
    deadline_ms: i64,
) -> Result<(), UsageError> {
    crate::service::client::deadline_remaining(deadline_ms)?;
    let client = crate::service::client::Client::connect(directory, &std::env::current_dir()?)?;
    let (plan, json_plan) = client.gc_plan(
        key,
        deadline_ms,
        parsed.include_active_gate_cache,
        parsed.full_scan,
    )?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&json_plan)?);
    } else {
        render_gc_plan(&plan, parsed.detail, parsed.full_scan);
    }
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn run_shared_gc_plan(
    _parsed: &Parsed,
    _directory: &Path,
    _key: &str,
    _deadline_ms: i64,
) -> Result<(), UsageError> {
    Err(UsageError::Message(
        "shared planning requires Unix sockets".into(),
    ))
}
