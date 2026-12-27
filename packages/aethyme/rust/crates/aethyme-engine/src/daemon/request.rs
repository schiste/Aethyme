//! The client side of the daemon socket.

use super::*;

// Response objects are keyed by the original string. Keep the first occurrence
// and validate the entire batch before opening the store.
pub(super) fn batch_keys<'a>(
    request: &'a serde_json::Value,
    field: &str,
) -> Result<Vec<&'a str>, String> {
    let values = request
        .get(field)
        .and_then(|v| v.as_array())
        .filter(|values| !values.is_empty())
        .ok_or_else(|| format!("missing or empty `{field}` array"))?;
    let mut seen = std::collections::HashSet::new();
    let mut keys = Vec::new();
    for (index, value) in values.iter().enumerate() {
        let key = value
            .as_str()
            .ok_or_else(|| format!("{field}[{index}] must be a string"))?;
        if seen.insert(key) {
            keys.push(key);
        }
    }
    Ok(keys)
}

pub(super) fn symbol_limit(request: &serde_json::Value) -> Result<usize, &'static str> {
    match request.get("limit") {
        None => Ok(20),
        Some(value) => value
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("limit must be a non-negative integer"),
    }
}

pub(super) fn repo_from_state(state: &Arc<Mutex<DaemonState>>) -> PathBuf {
    let s = state.lock().expect("daemon state lock poisoned");
    s.repo.clone()
}

pub(super) fn open_daemon_store(repo: &Path) -> Result<ReadOnlyGraphStore, String> {
    GraphStore::open_read_only(repo).map_err(|e| e.to_string())
}
