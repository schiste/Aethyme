//! Reading what each surface currently has installed.

use super::*;

impl SurfaceStatus {
    pub(super) fn installed(&self) -> bool {
        self.plugin_version.is_some()
    }
}

/// Find the plugin in either surface's `plugin list --json`.
///
/// The two shapes differ — Codex nests under `installed` and keys the id
/// `pluginId`, Claude Code returns a bare array keyed `id` — and both
/// are free to change. Walking the tree for the id costs nothing and
/// survives a reshuffle that a typed deserialiser would not.
pub(super) fn find_plugin(value: &serde_json::Value) -> Option<(Option<String>, Option<bool>)> {
    match value {
        serde_json::Value::Object(map) => {
            let id = map
                .get("pluginId")
                .or_else(|| map.get("id"))
                .and_then(serde_json::Value::as_str);
            if id == Some(PLUGIN_ID) {
                return Some((
                    map.get("version")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string),
                    map.get("enabled").and_then(serde_json::Value::as_bool),
                ));
            }
            map.values().find_map(find_plugin)
        }
        serde_json::Value::Array(items) => items.iter().find_map(find_plugin),
        _ => None,
    }
}

/// First executable named `name` on `PATH`, resolved the way a shell
/// would — which is the way the shim will resolve it.
pub(super) fn resolved_cli() -> ResolvedCli {
    let path = resolve_on_path("aethyme");
    let version = path
        .as_ref()
        .and_then(|path| first_line_of(&path.to_string_lossy(), &["--version"]));
    let answers_hook = path.as_deref().and_then(probe_hook);
    ResolvedCli {
        path,
        version,
        answers_hook,
    }
}

pub(super) fn surface_status(surface: Surface) -> SurfaceStatus {
    let Some(binary) = resolve_on_path(surface.binary()) else {
        return SurfaceStatus {
            surface,
            cli_present: false,
            plugin_version: None,
            enabled: None,
        };
    };
    let listing = Command::new(&binary)
        .args(["plugin", "list", "--json"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| serde_json::from_slice::<serde_json::Value>(&output.stdout).ok());
    let found = listing.as_ref().and_then(find_plugin);
    SurfaceStatus {
        surface,
        cli_present: true,
        plugin_version: found.as_ref().and_then(|(version, _)| version.clone()),
        enabled: found.and_then(|(_, enabled)| enabled),
    }
}
