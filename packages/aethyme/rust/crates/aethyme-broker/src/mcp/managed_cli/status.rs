use super::*;

// ---------------------------------------------------------------------------
// status

/// The `managed` section of `aethyme mcp status --json`.
pub fn status_value(loaded: &Loaded) -> Value {
    let set = MatchSet::from_loaded(loaded);
    let Some(host) = super::super::host_directory() else {
        return json!({"entries": entries_json(&set), "state": "host_state_unavailable"});
    };
    let interception = intercept::status(&host, &set, std::env::var_os("PATH").as_deref());
    let bypass = bypass::scan(&set, Some(&host), bypass::BUDGET);
    let repair_on_session_start = match repair::repair_on_session_start(&host) {
        Ok(on) => json!(on),
        Err(message) => json!({"error": message}),
    };
    json!({
        "entries": entries_json(&set),
        "interception": interception,
        "bypass": bypass,
        "repair_on_session_start": repair_on_session_start,
        "settings_file": host.join(repair::SETTINGS_FILE),
    })
}

/// The managed lines of `aethyme mcp status`.
pub fn print_status_text(loaded: &Loaded) {
    let set = MatchSet::from_loaded(loaded);
    if set.is_empty() {
        return;
    }
    let names: Vec<&str> = set
        .entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    println!("managed: {}", names.join(", "));
    let Some(host) = super::super::host_directory() else {
        return;
    };
    print_intercept_text(&intercept::status(
        &host,
        &set,
        std::env::var_os("PATH").as_deref(),
    ));
    print_bypass_text(&bypass::scan(&set, Some(&host), bypass::BUDGET), false);
}
