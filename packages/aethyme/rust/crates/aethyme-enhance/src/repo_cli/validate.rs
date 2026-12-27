//! The `validate-*-override` commands.

use super::*;

fn run_validate_override(rest: &[String], result: impl Fn(&Path) -> Value, event_type: &str) -> u8 {
    let parsed = match parse_args(rest, &[], &[]) {
        Ok(parsed) => parsed,
        Err(message) => return usage_error(&message),
    };
    let repo = match require_repo_dir(&parsed) {
        Ok(repo) => repo,
        Err(message) => return usage_error(&message),
    };
    let result = result(&repo);
    let mut payload = Value::object();
    for key in ["ok", "exists", "errors"] {
        payload.set(key, result.get(key).cloned().unwrap_or(Value::Null));
    }
    if let Err(code) = append_event_or_error(&repo, event_type, payload) {
        return code;
    }
    let ok = result.get("ok").map(Value::truthy).unwrap_or(false);
    let exists = result.get("exists").map(Value::truthy).unwrap_or(false);
    let path = result.get("path").map(Value::py_str).unwrap_or_default();
    if ok {
        if exists {
            println!("Valid override file: {path}");
        } else {
            println!("No override file present: {path}");
        }
        return 0;
    }
    eprintln!("Invalid override file: {path}");
    if let Some(errors) = result.get("errors").and_then(Value::as_array) {
        for error in errors {
            eprintln!("  - {}", error.py_str());
        }
    }
    1
}

pub(in crate::repo_cli) fn run_validate_onboarding_overrides(rest: &[String]) -> u8 {
    run_validate_override(
        rest,
        onboarding::validate_overrides,
        "repo.validate-onboarding-overrides",
    )
}

pub(in crate::repo_cli) fn run_validate_agents_overrides(rest: &[String]) -> u8 {
    run_validate_override(
        rest,
        agents::validate_agents_overrides,
        "repo.validate-agents-overrides",
    )
}
