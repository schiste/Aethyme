//! The `init-*-override` commands.

use super::*;

// ── overrides ───────────────────────────────────────────────────────────────

pub(in crate::repo_cli) fn write_override(
    dest: &Path,
    contents: &str,
    force: bool,
) -> std::io::Result<()> {
    use std::io::Write;
    if force {
        return std::fs::write(dest, contents);
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)?
        .write_all(contents.as_bytes())
}

fn run_init_override(
    rest: &[String],
    override_path: &str,
    template: Value,
    event_type: &str,
) -> u8 {
    let parsed = match parse_args(rest, &["--force"], &[]) {
        Ok(parsed) => parsed,
        Err(message) => return usage_error(&message),
    };
    let repo = match require_repo_dir(&parsed) {
        Ok(repo) => repo,
        Err(message) => return usage_error(&message),
    };
    let force = parsed.has_flag("--force");
    let dest = repo.join(override_path);
    if let Some(parent) = dest.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            return runtime_error(&format!("{}: {e}", parent.display()));
        }
    }
    let contents = format!("{}\n", pyjson::dumps_indent2(&template));
    if let Err(e) = write_override(&dest, &contents, force) {
        if !force && e.kind() == std::io::ErrorKind::AlreadyExists {
            return runtime_error(&format!(
                "{override_path} already exists. Use --force to overwrite."
            ));
        }
        return runtime_error(&format!("{}: {e}", dest.display()));
    }
    let mut payload = Value::object();
    payload.set("force", Value::Bool(force));
    payload.set("path", Value::str(override_path));
    if let Err(code) = append_event_or_error(&repo, event_type, payload) {
        return code;
    }
    println!("Wrote {override_path}");
    0
}

pub(in crate::repo_cli) fn run_init_onboarding_overrides(rest: &[String]) -> u8 {
    run_init_override(
        rest,
        onboarding::ONBOARDING_OVERRIDE_PATH,
        onboarding::override_template(),
        "repo.init-onboarding-overrides",
    )
}

pub(in crate::repo_cli) fn run_init_agents_overrides(rest: &[String]) -> u8 {
    run_init_override(
        rest,
        AGENTS_OVERRIDE_PATH,
        agents::agents_override_template(),
        "repo.init-agents-overrides",
    )
}
