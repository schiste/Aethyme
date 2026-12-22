use super::*;

pub(super) fn blocked(original: &[u8], scenario: Scenario) -> io::Result<Option<&'static str>> {
    let old: BTreeMap<String, String> = serde_json::from_slice(original)?;
    let state = pair_state(
        old.get("aethyme").map(String::as_str),
        old.get("aethyme-engine-cli").map(String::as_str),
    );
    Ok(if old.contains_key("session_pin") {
        Some("drain_sessions")
    } else if !old.is_empty() && !matches!(state, PairState::Aligned(_)) {
        Some("binary_skew")
    } else if scenario == Scenario::RebuildFailure {
        Some("rebuild_unavailable")
    } else {
        None
    })
}

pub(super) fn rebuild(snapshot: &knowledge::Snapshot) -> io::Result<Vec<u8>> {
    let revision = &snapshot.revision;
    let version = env!("CARGO_PKG_VERSION");
    let mut surfaces = BTreeMap::new();
    for surface in ["skill", "hook", "mcp", "consumer"] {
        surfaces.insert(surface,serde_json::json!({"program":"aethyme","version":version,"knowledge_schema":VERSION,"source_revision":revision}));
    }
    let graph = snapshot
        .entries
        .values()
        .map(|entry| (&entry.node, &entry.links))
        .collect::<Vec<_>>();
    serde_json::to_vec(&serde_json::json!({
      "schema_version":1,
      "programs":{"aethyme":version},
      "compatibility":{
         "repository":crate::REPOSITORY_SCHEMA_VERSION,
         "broker":crate::BROKER_STORAGE_CURRENT_SCHEMA,
         "engine":crate::ENGINE_PROTOCOL_VERSION,
         "knowledge":VERSION
      },
      "clients":surfaces,
      "revision":revision,
      "graph":graph
    }))
    .map_err(io::Error::other)
}
