//! The client side of the daemon socket.

use super::*;

pub(super) fn daemon_ping_payload(
    repo: &Path,
    store: &ReadOnlyGraphStore,
) -> Result<serde_json::Value, String> {
    let overview = store
        .overview_v2(OverviewV2Limits::default())
        .map_err(|e| e.to_string())?;
    let files = overview
        .repo
        .as_ref()
        .map(|repo| repo.file_count)
        .unwrap_or(0);
    let functions = store
        .functions_under_path("")
        .map_err(|e| e.to_string())?
        .len();
    let edges = store.edge_count().map_err(|e| e.to_string())?;
    Ok(serde_json::json!({
        "ok": true,
        "repo": repo.display().to_string(),
        "backend": "redb",
        "files": files,
        "functions": functions,
        "edges": edges,
    }))
}

pub(super) fn send_error(stream: &mut UnixStream, message: &str) {
    let env = ErrorEnvelope {
        ok: false,
        error: message,
    };
    if let Ok(s) = serde_json::to_string(&env) {
        let _ = stream.write_all(s.as_bytes());
        let _ = stream.write_all(b"\n");
    }
}

pub(super) fn send_ok_value(stream: &mut UnixStream, value: serde_json::Value) {
    if let Ok(s) = serde_json::to_string(&value) {
        let _ = stream.write_all(s.as_bytes());
        let _ = stream.write_all(b"\n");
    }
}

/// Send `{"ok": true, "result": <raw_json>}` without re-parsing `raw_json`.
pub(super) fn send_ok_raw(stream: &mut UnixStream, raw_json: &str) {
    let _ = stream.write_all(br#"{"ok":true,"result":"#);
    let _ = stream.write_all(raw_json.as_bytes());
    let _ = stream.write_all(b"}\n");
}
