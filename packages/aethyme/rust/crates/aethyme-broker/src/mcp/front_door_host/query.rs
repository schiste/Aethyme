use super::*;

/// The authenticated status of the front door on `port`. The token is sent
/// only after [`verify_front_door`] proved who listens; `Err` says why not.
pub fn query_status(directory: &Path, port: u16, token: &str) -> Result<Value, String> {
    verify_live(directory, port)?;
    fetch_status(port, token).ok_or_else(|| "no_status_answer".to_string())
}

pub(super) fn fetch_status(port: u16, token: &str) -> Option<Value> {
    let target = super::super::http::parse_url(&format!("http://127.0.0.1:{port}{STATUS_PATH}"))?;
    let mut response = super::super::http::request(
        &target,
        "GET",
        &[("Authorization", format!("Bearer {token}"))],
        None,
        Some(Duration::from_secs(3)),
    )
    .ok()?;
    if response.status != 200 {
        return None;
    }
    let mut bytes = Vec::new();
    io::Read::read_to_end(&mut response.body, &mut bytes).ok()?;
    let status: Value = serde_json::from_slice(&bytes).ok()?;
    (status.get("schema").and_then(Value::as_str) == Some(STATUS_SCHEMA)).then_some(status)
}

pub(super) fn new_session() -> io::Result<()> {
    // SAFETY: runs between fork and exec; setsid is async-signal-safe.
    if unsafe { libc::setsid() } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
