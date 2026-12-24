//! `broker hooks`, `quick-test` and `verify-loop`.

use super::*;

/// `broker hooks`.
pub(in super::super) fn run_hooks(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or(UsageError::Message(
            "hooks requires an action: install, uninstall, status, or snippet".into(),
        ))?;
    // Hook management needs only the git repo — never the broker
    // db, so `hooks install` on a fresh clone creates no state.
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    match action {
        "install" => {
            let repo = crate::GitRepo::discover(&cwd)?;
            let binary = std::env::current_exe().map_err(|err| {
                UsageError::Message(format!("cannot resolve the aethyme binary: {err}"))
            })?;
            let reports = crate::hooks::install(&repo, &binary)?;
            render_hook_reports(&reports, parsed.json)?;
            if !parsed.json {
                out!(
                    "Hooks are shared by every worktree. Uninstall any time with \
                     `aethyme broker advanced hooks uninstall`."
                );
            }
        }
        "uninstall" => {
            let repo = crate::GitRepo::discover(&cwd)?;
            let reports = crate::hooks::uninstall(&repo)?;
            render_hook_reports(&reports, parsed.json)?;
        }
        "status" => {
            let repo = crate::GitRepo::discover(&cwd)?;
            let reports = crate::hooks::status(&repo)?;
            render_hook_reports(&reports, parsed.json)?;
        }
        "snippet" => {
            let hook = parsed.positional.get(1).ok_or_else(|| {
                UsageError::Message(
                    "hooks snippet requires pre-commit, post-commit, or pre-push".into(),
                )
            })?;
            if parsed.positional.len() != 2 {
                return Err(UsageError::Message(
                    "hooks snippet accepts exactly one hook name".into(),
                ));
            }
            let binary = std::env::current_exe().map_err(|err| {
                UsageError::Message(format!("cannot resolve the aethyme binary: {err}"))
            })?;
            let snippet = crate::hooks::snippet(hook, &binary)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&snippet)?);
            } else {
                out!("{}", snippet.snippet);
            }
        }
        // Internal entry points the installed shims call.
        "pre-commit" => {
            if let Err(err) = crate::hooks::run_pre_commit(&cwd) {
                if let Some(code) = err.exit_code() {
                    return Err(UsageError::Exit {
                        message: err.to_string(),
                        code,
                    });
                }
                return Err(err.into());
            }
        }
        "post-commit" => crate::hooks::run_post_commit(&cwd),
        "pre-push" => {
            if parsed.positional.len() > 3 {
                return Err(UsageError::Message(
                    "hooks pre-push takes Git's remote name and optional URL only".into(),
                ));
            }
            let mut updates = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut updates).map_err(
                |error| UsageError::Message(format!("cannot read pre-push ref updates: {error}")),
            )?;
            crate::hooks::run_pre_push(&cwd, &updates)?;
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown hooks action {other:?} — expected install, uninstall, status, snippet, pre-commit, post-commit, or pre-push"
            )));
        }
    }
    Ok(())
}

/// `broker quick-test`.
pub(in super::super) fn run_quick_test(parsed: Parsed) -> Result<(), UsageError> {
    let mode = if parsed.chau7 {
        crate::QuickTestMode::Chau7
    } else {
        crate::QuickTestMode::Generic
    };
    let report = crate::run_broker_quick_test_with_options(
        mode,
        crate::QuickTestOptions {
            with_gate: parsed.with_gate,
        },
    )?;
    render_quick_test_report(&report, parsed.json)?;
    Ok(())
}

/// `broker verify-loop` | `broker e2e`.
pub(in super::super) fn run_verify_loop(parsed: Parsed) -> Result<(), UsageError> {
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    let report = broker.verify_loop_from(&cwd)?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        render_verify_loop_report(&report);
        if !report.ok {
            return Err(UsageError::Message("broker verify-loop failed".into()));
        }
    }
    Ok(())
}
