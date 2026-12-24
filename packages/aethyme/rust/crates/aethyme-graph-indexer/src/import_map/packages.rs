//! Package manifests and the configuration fingerprint.

use super::*;

pub(in crate::import_map) fn parse_package(path: &str, bytes: &[u8]) -> Option<(String, Package)> {
    let value = json_of(bytes)?;
    let name = value.get("name")?.as_str()?.to_string();
    let mut package = Package {
        dir: dirname(path).to_string(),
        ..Package::default()
    };
    for field in ["types", "typings", "module", "main", "source"] {
        if let Some(entry) = value.get(field).and_then(|entry| entry.as_str()) {
            package.root_entries.push(entry.to_string());
        }
    }
    if let Some(exports) = value.get("exports") {
        match exports {
            serde_json::Value::Object(map) if map.keys().any(|key| key.starts_with('.')) => {
                for (key, target) in map {
                    let mut targets = Vec::new();
                    collect_strings(target, &mut targets);
                    package.exports.push((key.clone(), targets));
                }
            }
            other => {
                let mut targets = Vec::new();
                collect_strings(other, &mut targets);
                package.exports.push((".".to_string(), targets));
            }
        }
    }
    Some((name, package))
}

// --- the build ------------------------------------------------------------

pub(in crate::import_map) fn config_fingerprint(tree: &[TreeEntry]) -> String {
    let mut hasher = blake3::Hasher::new();
    for entry in tree {
        if is_config_path(&entry.path) {
            hasher.update(entry.path.as_bytes());
            hasher.update(&[0]);
            hasher.update(&entry.oid);
        } else if is_python_root_marker(&entry.path) {
            hasher.update(entry.path.as_bytes());
            hasher.update(&[1]);
        }
    }
    hasher.finalize().to_hex().to_string()
}
