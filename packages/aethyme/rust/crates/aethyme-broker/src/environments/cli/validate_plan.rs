//! The validate and plan commands.

use super::{
    Failure, Options, Output, VALIDATE_SCHEMA, advisory_plans, check, compile_context, render_plan,
    workspace,
};
use crate::environments::ENVIRONMENTS_FILE;
use crate::environments::compile::{compile, default_profile_name};
use crate::environments::validate::Diagnostic;
use crate::exit_status;
use serde_json::json;

pub(super) fn run_validate(options: &Options) -> Result<Output, Failure> {
    let workspace = workspace(options)?;
    let checked = check(&workspace)?;
    let valid = checked.diagnostics.is_empty();
    let profiles: Vec<&str> = checked
        .file
        .iter()
        .flat_map(|file| file.profiles.iter().map(|p| p.name.as_str()))
        .collect();
    let value = json!({
        "schema": VALIDATE_SCHEMA,
        "file": ENVIRONMENTS_FILE,
        "host_file": checked.host_label,
        "file_digest": checked.digest,
        "valid": valid,
        "profiles": profiles,
        "diagnostics": checked.diagnostics,
    });
    let mut text = String::new();
    if valid {
        text.push_str(&format!(
            "{ENVIRONMENTS_FILE}: valid ({} profile{}: {})\n",
            profiles.len(),
            if profiles.len() == 1 { "" } else { "s" },
            profiles.join(", ")
        ));
    } else {
        for diagnostic in &checked.diagnostics {
            text.push_str(&diagnostic.render());
            text.push('\n');
        }
        text.push_str(&format!(
            "{} problem{} found\n",
            checked.diagnostics.len(),
            if checked.diagnostics.len() == 1 {
                ""
            } else {
                "s"
            }
        ));
    }
    let exit = if valid {
        exit_status::SUCCESS
    } else {
        exit_status::VERIFICATION_FAILED
    };
    Ok((value, text, exit))
}

pub(super) fn run_plan(options: &Options) -> Result<Output, Failure> {
    let workspace = workspace(options)?;
    let checked = check(&workspace)?;
    let file = match (&checked.file, checked.diagnostics.is_empty()) {
        (Some(file), true) => file,
        _ => {
            let first = checked
                .diagnostics
                .first()
                .map(Diagnostic::render)
                .unwrap_or_default();
            return Err(Failure {
                code: "invalid_environments_file",
                message: format!(
                    "{} validation problem(s); first: {first}",
                    checked.diagnostics.len()
                ),
                next_action: "run `aethyme env validate` and fix every problem".into(),
                exit: exit_status::VERIFICATION_FAILED,
            });
        }
    };
    let profile = options
        .profile
        .as_deref()
        .or_else(|| default_profile_name(file))
        .unwrap_or_default()
        .to_string();
    let context = compile_context(&workspace, &checked.digest);
    let compiled =
        compile(file, &checked.host, &profile, ENVIRONMENTS_FILE, &context).map_err(|error| {
            Failure {
                code: "unknown_profile",
                message: error.to_string(),
                next_action: format!(
                    "pass --profile with one of: {}",
                    file.profiles
                        .iter()
                        .map(|p| p.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                exit: exit_status::USAGE,
            }
        })?;
    // Optional components are off unless `env up` selects them (E20).
    let mut compiled = compiled;
    super::super::compile::select_components(&mut compiled, &Default::default());
    let plans = advisory_plans(&compiled)?;
    Ok(render_plan(&compiled, plans))
}
