//! `aethyme broker advanced main-checkout rescue`: argument handling and
//! rendering for [`crate::main_checkout_sync::rescue`].

use super::*;
use crate::main_checkout_sync::rescue::{self, Request};

pub(super) fn run_main_checkout(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or_else(|| UsageError::Message("main-checkout requires an action: rescue".into()))?;
    if action != "rescue" {
        return Err(UsageError::Message(format!(
            "unknown main-checkout action {action:?} — expected rescue"
        )));
    }
    if parsed.positional.len() > 1 {
        return Err(UsageError::Message(
            "main-checkout rescue takes no positional arguments".into(),
        ));
    }
    if parsed.fetch && !parsed.apply {
        return Err(UsageError::Exit {
            message: "main-checkout rescue --fetch needs --apply: a plan changes nothing, and a fetch updates the remote-tracking ref".into(),
            code: crate::exit_status::USAGE,
        });
    }
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    let main_root = crate::git::GitRepo::discover(&cwd)?.main_root()?;
    let report = rescue::rescue(
        &main_root,
        Request {
            apply: parsed.apply,
            fetch: parsed.fetch,
        },
    );
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        out!("{}", rescue::render_text(&report).trim_end());
    }
    match rescue::exit_code(&report) {
        crate::exit_status::SUCCESS => Ok(()),
        code => Err(UsageError::SilentExit(code)),
    }
}
