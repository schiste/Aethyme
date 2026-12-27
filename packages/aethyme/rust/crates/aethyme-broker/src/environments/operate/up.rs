//! The up command.

use super::{
    attach_shared, choose_profile, describe, existing_at_or_above, lifecycle_failure, open,
    replace_below_minimum,
};
use crate::environments::ENVIRONMENTS_FILE;
use crate::environments::cli::{
    Failure, Options, Output, UP_SCHEMA, check, compile_context, environment_failure, workspace,
};
use crate::environments::compile::compile;
use crate::environments::lifecycle::UpOptions;
use crate::exit_status;
use serde_json::json;
use std::time::Duration;

pub(in crate::environments) fn run_up(options: &Options) -> Result<Output, Failure> {
    let workspace = workspace(options)?;
    let checked = check(&workspace)?;
    let file = match (&checked.file, checked.diagnostics.is_empty()) {
        (Some(file), true) => file,
        _ => {
            return Err(Failure {
                code: "invalid_environments_file",
                message: format!(
                    "{ENVIRONMENTS_FILE} has {} validation problem(s)",
                    checked.diagnostics.len()
                ),
                next_action: "run `aethyme env validate` and fix every problem".into(),
                exit: exit_status::VERIFICATION_FAILED,
            });
        }
    };
    let (base, changed) = super::super::infer::changed_paths(&workspace.worktree_root)
        .map_err(environment_failure)?;
    let inference = super::super::infer::infer(file, &changed).map_err(environment_failure)?;
    let mut profile = choose_profile(file, &inference, options)?;
    let empty = |name: &str| {
        file.profiles
            .iter()
            .any(|p| p.name == name && p.components.is_empty())
    };
    // An empty profile needs no supervisor: nothing will be registered.
    let (mut lifecycle, mut warning) = open("env up", !empty(&profile))?;
    if options.profile.is_none()
        && let Some(higher) =
            existing_at_or_above(&lifecycle, &workspace.worktree_root, file, &inference)?
    {
        // Reuse a deliberately higher environment rather than start a second,
        // cheaper one beside it.
        if empty(&profile) && !empty(&higher) {
            (lifecycle, warning) = open("env up", true)?;
        }
        profile = higher;
    }
    if empty(&profile) {
        return Ok(nothing_needed(&profile, base.as_deref(), &inference));
    }
    let context = compile_context(&workspace, &checked.digest);
    let snapshot =
        compile(file, &checked.host, &profile, ENVIRONMENTS_FILE, &context).map_err(|error| {
            Failure {
                code: "unknown_profile",
                message: error.to_string(),
                next_action: "pass --profile with a declared profile".into(),
                exit: exit_status::USAGE,
            }
        })?;
    let main_root = workspace.repo.main_root().ok();
    let mut snapshot = snapshot;
    // Optional components (E20): the ones the diff enables, the ones named
    // with --component, and the ones the running environment already has,
    // so a later plain `env up` never drops what was selected.
    let mut selected = super::super::infer::enabled_components(&snapshot, &changed)
        .map_err(environment_failure)?;
    for name in &options.components {
        if !snapshot.components.iter().any(|c| &c.name == name) {
            return Err(Failure {
                code: "unknown_component",
                message: format!("profile {profile} has no component {name:?}"),
                next_action: "pass --component with a component of the profile".into(),
                exit: exit_status::USAGE,
            });
        }
        selected.insert(name.clone());
    }
    if let Ok(Some(existing)) = lifecycle.store.get(&snapshot.env_id)
        && existing.phase.retains_worktree()
    {
        selected.extend(existing.snapshot.components.into_iter().map(|c| c.name));
    }
    super::super::compile::select_components(&mut snapshot, &selected);
    attach_shared(
        &mut lifecycle,
        &mut snapshot,
        main_root.as_deref(),
        &checked.host,
        options,
    )?;
    let record = lifecycle
        .up(
            &snapshot,
            &workspace.worktree_root,
            main_root.as_deref(),
            None,
            &UpOptions {
                wait: Duration::from_secs(options.wait_seconds),
                reconfigure: options.reconfigure,
                recreate: options.recreate.clone(),
            },
        )
        .map_err(lifecycle_failure)?;
    // Only now that the new environment is up are cheaper ones retired.
    let (replaced, kept) =
        replace_below_minimum(&mut lifecycle, &workspace.worktree_root, file, &inference);
    let (mut value, mut text) = describe(&lifecycle, &record);
    if let Some(warning) = &warning {
        value["warning"] = json!(warning);
        text.push_str(&format!("warning: {warning}\n"));
    }
    if base.is_none() {
        let warning = "no diff base (aethyme/integration or the remote default branch): only uncommitted changes were inferred";
        value["inference_warning"] = json!(warning);
        text.push_str(&format!("warning: {warning}\n"));
    }
    if !kept.is_empty() {
        value["kept_below_minimum"] = json!(kept);
        for (env_id, why) in &kept {
            text.push_str(&format!(
                "kept below-minimum environment {env_id}: {why}; `env down {env_id}` when done\n"
            ));
        }
    }
    if let Some(reason) = options.reason.as_deref()
        && super::super::infer::profile_rank(file, &record.profile)
            .is_some_and(|r| r > inference.rank)
    {
        lifecycle
            .store
            .note(
                &record.env_id,
                "profile above inferred minimum",
                "env up",
                Some(&json!({
                    "profile": record.profile,
                    "inferred_minimum": inference.minimum,
                    "reason": reason,
                })),
            )
            .map_err(|error| environment_failure(error.to_string()))?;
    }
    value["inference"] = json!({
        "base": base,
        "minimum": inference.minimum,
        "fired": inference.fired,
    });
    if !replaced.is_empty() {
        value["replaced"] = json!(replaced);
        text.push_str(&format!(
            "replaced below-minimum environment(s): {}\n",
            replaced.join(", ")
        ));
    }
    value["schema"] = json!(UP_SCHEMA);
    Ok((value, text, exit_status::SUCCESS))
}

/// `env up` on a profile with no components (#1289): nothing is registered,
/// reserved or started.
fn nothing_needed(
    profile: &str,
    base: Option<&str>,
    inference: &super::super::infer::Inference,
) -> Output {
    let value = json!({
        "schema": UP_SCHEMA,
        "nothing_needed": true,
        "profile": profile,
        "inference": {
            "base": base,
            "minimum": inference.minimum,
            "fired": inference.fired,
        },
    });
    let text = format!("no environment needed (profile {profile} has no components)\n");
    (value, text, exit_status::SUCCESS)
}
