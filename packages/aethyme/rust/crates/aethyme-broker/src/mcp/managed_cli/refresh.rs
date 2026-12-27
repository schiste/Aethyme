use super::*;

pub(super) fn find_server<'a>(servers: &'a mut ArrayOfTables, name: &str) -> Option<&'a mut Table> {
    servers
        .iter_mut()
        .find(|table| table.get("name").and_then(Item::as_str) == Some(name))
}

/// After a change to the managed list: refresh interception when installed.
pub(super) fn refresh_interception(host: &Path) -> (MatchSet, Value) {
    let set = MatchSet::from_loaded(&load_host(host));
    let refreshed = match intercept::regenerate_if_installed(host, &set) {
        Ok(Some(report)) => json!({"state": "refreshed", "report": report}),
        Ok(None) => json!({"state": "not_installed"}),
        Err(message) => json!({"state": "failed", "message": message}),
    };
    (set, refreshed)
}

pub(super) fn print_refresh_text(refreshed: &Value) {
    match refreshed["state"].as_str() {
        Some("refreshed") => println!("  interception refreshed (shims and match file)"),
        Some("failed") => println!(
            "  interception NOT refreshed: {}",
            refreshed["message"].as_str().unwrap_or_default()
        ),
        _ => println!("  interception is not installed (`aethyme mcp intercept install`)"),
    }
}
