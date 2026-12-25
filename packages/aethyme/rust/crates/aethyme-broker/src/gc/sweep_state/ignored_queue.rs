//! The queue of interrupted ignored directories.

use super::*;

pub(in super::super) fn decode_interrupted_ignored_directories(
    value: Option<&str>,
) -> Result<Vec<String>, ()> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok(Vec::new());
    };
    if value.len() > ARTIFACT_SWEEP_INTERRUPTED_VALUE_MAX_BYTES {
        return Err(());
    }
    let queue: InterruptedIgnoredDirectoryQueue = serde_json::from_str(value).map_err(|_| ())?;
    if queue.version != IGNORED_DIRECTORY_QUEUE_SCHEMA_VERSION
        || queue.paths.len() > ARTIFACT_SWEEP_INTERRUPTED_PATHS_MAX
    {
        return Err(());
    }
    let mut paths = Vec::with_capacity(queue.paths.len());
    let mut seen = BTreeSet::new();
    for entry in queue.paths {
        let path = Path::new(&entry.path);
        if !path.is_absolute() || has_parent_dir_component(path) || !seen.insert(entry.path.clone())
        {
            return Err(());
        }
        paths.push(entry.path);
    }
    Ok(paths)
}

pub(in super::super) fn encode_interrupted_ignored_directories(paths: &[String]) -> Option<String> {
    if paths.len() > ARTIFACT_SWEEP_INTERRUPTED_PATHS_MAX {
        return None;
    }
    let mut entries = Vec::with_capacity(paths.len());
    let mut seen = BTreeSet::new();
    for path in paths {
        let candidate = Path::new(path);
        if !candidate.is_absolute()
            || has_parent_dir_component(candidate)
            || !seen.insert(path.clone())
        {
            return None;
        }
        entries.push(InterruptedIgnoredDirectory {
            kind: InterruptedIgnoredDirectoryKind::IgnoredDirectoryRoot,
            path: path.clone(),
        });
    }
    let value = if entries.is_empty() {
        String::new()
    } else {
        serde_json::to_string(&InterruptedIgnoredDirectoryQueue {
            version: IGNORED_DIRECTORY_QUEUE_SCHEMA_VERSION,
            paths: entries,
        })
        .ok()?
    };
    (value.len() <= ARTIFACT_SWEEP_INTERRUPTED_VALUE_MAX_BYTES).then_some(value)
}

pub(in super::super) fn persist_interrupted_ignored_directories(
    store: &mut crate::BrokerStore,
    namespace: &str,
    paths: &[String],
) -> Result<bool, BrokerOpError> {
    let Some(value) = encode_interrupted_ignored_directories(paths) else {
        return Ok(false);
    };
    store.meta_set(
        &scoped_artifact_sweep_key(namespace, ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY),
        &value,
    )?;
    Ok(true)
}
