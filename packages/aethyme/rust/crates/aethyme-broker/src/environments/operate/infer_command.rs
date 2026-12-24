//! The infer command.

use crate::environments::ENVIRONMENTS_FILE;
use crate::environments::cli::{Failure, Options, Output, check, environment_failure, workspace};
use crate::exit_status;
use serde_json::json;

pub(in crate::environments) fn run_infer(options: &Options) -> Result<Output, Failure> {
    let workspace = workspace(options)?;
    let checked = check(&workspace)?;
    let file = match (&checked.file, checked.diagnostics.is_empty()) {
        (Some(file), true) => file,
        _ => {
            return Err(Failure {
                code: "invalid_environments_file",
                message: format!("{ENVIRONMENTS_FILE} has validation problems"),
                next_action: "run `aethyme env validate` and fix every problem".into(),
                exit: exit_status::VERIFICATION_FAILED,
            });
        }
    };
    if let Some(range) = &options.range {
        let report = super::super::infer::infer_range(&workspace.worktree_root, file, range)
            .map_err(environment_failure)?;
        let mut text = format!("{} commit(s) in {range}\n", report.commits);
        for (profile, count) in &report.profiles {
            text.push_str(&format!(
                "  {profile:<16} {count:>6}{}\n",
                report
                    .top_rule
                    .get(profile)
                    .map(|rule| format!("  (most often: {rule})"))
                    .unwrap_or_default()
            ));
        }
        return Ok((
            json!({ "schema": super::super::cli::INFER_SCHEMA, "range": range, "report": report }),
            text,
            exit_status::SUCCESS,
        ));
    }
    let (base, changed) = super::super::infer::changed_paths(&workspace.worktree_root)
        .map_err(environment_failure)?;
    let inference = super::super::infer::infer(file, &changed).map_err(environment_failure)?;
    let mut text = format!(
        "minimum profile: {} ({} changed path(s))\n",
        inference.minimum, inference.changed
    );
    for fired in &inference.fired {
        text.push_str(&format!(
            "  rule {} -> {}: {}\n",
            fired.rule,
            fired.min_profile,
            fired.paths.join(", ")
        ));
    }
    if !inference.unmatched.is_empty() {
        text.push_str(&format!(
            "  unmatched: {}\n",
            inference.unmatched.join(", ")
        ));
    }
    Ok((
        json!({ "schema": super::super::cli::INFER_SCHEMA, "base": base, "inference": inference }),
        text,
        exit_status::SUCCESS,
    ))
}
