//! The session-start hook entry in the settings value.

use super::*;

pub(crate) fn settings_has_hook(settings: &Value) -> bool {
    if settings.get("disableAllHooks") == Some(&Value::Bool(true)) {
        return false;
    }
    settings
        .get("hooks")
        .and_then(|hooks| hooks.get("SessionStart"))
        .is_some_and(settings_has_hook_entry)
}

fn settings_has_hook_entry(session_start: &Value) -> bool {
    let Some(entries) = session_start.as_array() else {
        return false;
    };
    entries.iter().any(|entry| {
        entry.is_object()
            && entry
                .get("hooks")
                .filter(|hooks| hooks.truthy())
                .and_then(Value::as_array)
                .map(|hooks| {
                    hooks.iter().any(|hook| {
                        hook.get("type").and_then(Value::as_str) == Some("command")
                            && hook.get("command").and_then(Value::as_str) == Some(HOOK_COMMAND)
                    })
                })
                .unwrap_or(false)
    })
}

fn session_start_hook_entry() -> Value {
    let mut hook = Value::object();
    hook.set("type", Value::str("command"));
    hook.set("command", Value::str(HOOK_COMMAND));
    let mut entry = Value::object();
    entry.set("matcher", Value::str(""));
    entry.set("hooks", Value::Array(vec![hook]));
    entry
}

/// Wire the SessionStart hook into parsed settings, repairing a non-object
/// `hooks` or non-array `SessionStart` like the Python flow. Returns whether
/// anything changed; settings that already run the hook are left untouched.
pub(in crate::deploy) fn add_session_start_hook(settings: &mut Value) -> bool {
    // settings.setdefault("hooks", {}) with the non-dict repair.
    let hooks_ok = settings.get("hooks").map(Value::is_object).unwrap_or(false);
    if !hooks_ok {
        settings.set("hooks", Value::object());
    }
    let mut hooks = settings.get("hooks").cloned().expect("just ensured");
    let session_ok = hooks
        .get("SessionStart")
        .map(Value::is_array)
        .unwrap_or(false);
    if !session_ok {
        hooks.set("SessionStart", Value::Array(vec![]));
    }
    let mut session_start = hooks.get("SessionStart").cloned().expect("just ensured");

    if settings_has_hook_entry(&session_start) {
        return false;
    }

    if let Value::Array(entries) = &mut session_start {
        entries.push(session_start_hook_entry());
    }
    hooks.set("SessionStart", session_start);
    settings.set("hooks", hooks);
    true
}
