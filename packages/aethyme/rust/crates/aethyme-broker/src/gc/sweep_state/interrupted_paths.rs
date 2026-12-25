//! Recording interrupted paths.

use super::*;

/// Keep a one-path marker compatible with older brokers and encode multiple
/// interrupted trees without ambiguous path delimiters.
pub(in super::super) fn encode_interrupted_paths(paths: &[String]) -> Option<String> {
    if paths.len() > ARTIFACT_SWEEP_INTERRUPTED_PATHS_MAX
        || paths.iter().any(|path| !Path::new(path).is_absolute())
    {
        return None;
    }
    let value = match paths {
        [] => String::new(),
        [path] => path.clone(),
        paths => serde_json::Value::Array(
            paths
                .iter()
                .cloned()
                .map(serde_json::Value::String)
                .collect(),
        )
        .to_string(),
    };
    (value.len() <= ARTIFACT_SWEEP_INTERRUPTED_VALUE_MAX_BYTES).then_some(value)
}

pub(in super::super) fn persist_interrupted_paths(
    store: &mut crate::BrokerStore,
    namespace: &str,
    paths: &[String],
) -> Result<bool, BrokerOpError> {
    let Some(value) = encode_interrupted_paths(paths) else {
        return Ok(false);
    };
    store.meta_set(
        &scoped_artifact_sweep_key(namespace, ARTIFACT_SWEEP_INTERRUPTED_KEY),
        &value,
    )?;
    Ok(true)
}
