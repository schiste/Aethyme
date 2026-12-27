//! `experience-status` and `hook-envelope`.

use super::*;

pub(in crate::repo_cli) fn run_experience_status(rest: &[String]) -> u8 {
    let parsed = match parse_args(rest, &["--json-output"], &[]) {
        Ok(parsed) => parsed,
        Err(message) => return usage_error(&message),
    };
    let repo = match require_repo_dir(&parsed) {
        Ok(repo) => repo,
        Err(message) => return usage_error(&message),
    };
    let status = match telemetry::write_status_artifacts(&repo) {
        Ok(status) => status,
        Err(message) => return runtime_error(&message),
    };
    if parsed.has_flag("--json-output") {
        println!("{}", pyjson::dumps_indent2(&status));
        return 0;
    }

    let empty = Value::object();
    let enhancement = status.get("enhancement").unwrap_or(&empty);
    let artifacts = status.get("artifacts").unwrap_or(&empty);
    let recommendation = status.get("recommended_next_action").unwrap_or(&empty);
    let py = |value: &Value, key: &str| -> String {
        match value.get(key) {
            Some(Value::Bool(b)) => py_bool(*b).to_string(),
            Some(other) => other.py_str(),
            None => "None".to_string(),
        }
    };
    println!("Experience status:");
    println!(
        "  Enhancement: installed={}, verified={}",
        py(enhancement, "installed"),
        py(enhancement, "verified"),
    );
    println!(
        "  Artifacts: onboarding={}, act={}, override_exists={}, regeneration_required={}",
        py(artifacts, "onboarding_present"),
        py(artifacts, "act_present"),
        py(artifacts, "override_exists"),
        py(artifacts, "override_regeneration_required"),
    );
    println!(
        "  Recommended next action: {}",
        py(recommendation, "command")
    );
    println!("  Reason: {}", py(recommendation, "reason"));
    println!(
        "  Wrote: .aethyme/generated/experience-status.json, .aethyme/generated/experience-status.md"
    );
    0
}

// ── commit hygiene ──────────────────────────────────────────────────────────

/// Hidden hook helper: wrap stdin in the SessionStart hook envelope.
///
/// python-retirement Phase 6 (2026-08-01). The deployed
/// `.claude/hooks/aethyme-load-context.sh` used a bare `python3`
/// heredoc to JSON-escape the collected AGENTS.md/CLAUDE.md text — the
/// last Python invocation on the product path. This is that heredoc,
/// natively: read the context from stdin, print
/// `{"hookSpecificOutput": {"hookEventName": …, "additionalContext": …}}`.
///
/// Stdin rather than argv on purpose. The heredoc passed the context as
/// `sys.argv[1]`, which put a whole AGENTS.md through the process
/// argument list — a large repo's guidance could hit `E2BIG` and take
/// context injection down with it. A pipe has no such ceiling and
/// preserves the bytes exactly.
///
/// Output is byte-identical to `json.dumps(...)`: `pyjson::dumps_compact`
/// applies Python's default separators and `ensure_ascii` escaping, so
/// deployed hooks emit the same envelope before and after the flip.
pub(in crate::repo_cli) fn run_hook_envelope(rest: &[String]) -> u8 {
    let parsed = match parse_args(rest, &[], &["--event"]) {
        Ok(parsed) => parsed,
        Err(message) => return usage_error(&message),
    };
    if let Some(extra) = parsed.positionals.first() {
        return usage_error(&format!("Got unexpected extra argument ({extra})"));
    }
    let event = parsed.last_option("--event").unwrap_or("SessionStart");

    let mut context = String::new();
    if let Err(error) = std::io::Read::read_to_string(&mut std::io::stdin(), &mut context) {
        return runtime_error(&format!("could not read hook context from stdin: {error}"));
    }
    // Nothing to inject: emit nothing and succeed. The hook protocol
    // treats empty stdout as "no context", so this keeps the shell's
    // `exit 0` short-circuit and the empty-input case identical.
    if context.is_empty() {
        return 0;
    }

    let mut inner = Value::object();
    inner.set("hookEventName", Value::str(event));
    inner.set("additionalContext", Value::str(context));
    let mut envelope = Value::object();
    envelope.set("hookSpecificOutput", inner);
    println!("{}", pyjson::dumps_compact(&envelope));
    0
}
