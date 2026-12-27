use super::*;

pub(super) struct Manifest {
    pub(super) version: Option<String>,
    pub(super) bin: Option<serde_json::Value>,
}

pub(super) fn read_manifest(package_dir: &Path) -> Option<Manifest> {
    let text = std::fs::read_to_string(package_dir.join("package.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some(Manifest {
        version: value
            .get("version")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        bin: value.get("bin").cloned(),
    })
}
