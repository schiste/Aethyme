//! Finding the runtime and reading what it printed.

use super::*;

pub(super) fn find_on_path(program: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

/// One JSON object per line, as `--format '{{json .}}'` prints them. Labels
/// arrive as `k=v,k=v` from Docker and as an object from Podman.
pub(super) fn parse_runtime_lines(
    kind: RuntimeResourceKind,
    text: &str,
) -> Result<Vec<RuntimeResource>, String> {
    let mut resources = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let value: serde_json::Value = serde_json::from_str(line)
            .map_err(|error| format!("unreadable container runtime line {line:?}: {error}"))?;
        let field = |names: &[&str]| {
            names
                .iter()
                .find_map(|name| value.get(*name).and_then(|field| field.as_str()))
                .map(str::to_string)
        };
        let (handle, name) = match kind {
            RuntimeResourceKind::Container => {
                let id = field(&["ID", "Id"]).ok_or("container line has no ID")?;
                let name = field(&["Names", "Name"]).unwrap_or_else(|| id.clone());
                (id, name)
            }
            RuntimeResourceKind::Volume => {
                let name = field(&["Name"]).ok_or("volume line has no Name")?;
                (name.clone(), name)
            }
        };
        let labels = match value.get("Labels") {
            Some(serde_json::Value::String(text)) => text
                .split(',')
                .filter_map(|pair| pair.split_once('='))
                .map(|(key, value)| (key.trim().to_string(), value.trim().to_string()))
                .collect(),
            Some(serde_json::Value::Object(map)) => map
                .iter()
                .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_string())))
                .collect(),
            _ => BTreeMap::new(),
        };
        resources.push(RuntimeResource {
            kind,
            handle,
            name,
            labels,
        });
    }
    Ok(resources)
}
