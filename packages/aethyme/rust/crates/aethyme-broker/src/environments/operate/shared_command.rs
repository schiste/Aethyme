//! Shared environments from the command line.

use super::{describe, lifecycle_failure, open};
use crate::environments::ENVIRONMENTS_FILE;
use crate::environments::cli::{
    Failure, Options, Output, check, compile_context, environment_failure, workspace,
};
use crate::environments::lifecycle::{Lifecycle, UpOptions};
use crate::environments::store::EnvironmentRecord;
use crate::exit_status;
use serde_json::{Value, json};
use std::time::Duration;

/// Bring up every shared environment `snapshot` uses and give each of its
/// components that environment's `AETHYME_SHARED_*` variables.
pub(super) fn attach_shared(
    lifecycle: &mut Lifecycle,
    snapshot: &mut super::super::compile::CompiledEnvironment,
    main_root: Option<&std::path::Path>,
    host: &super::super::spec::HostEnvironmentsFile,
    options: &Options,
) -> Result<(), Failure> {
    if snapshot.uses_shared.is_empty() {
        return Ok(());
    }
    let main_root = main_root.ok_or_else(|| {
        environment_failure("shared environments need the repository's main checkout".into())
    })?;
    let mut variables = Vec::new();
    for name in snapshot.uses_shared.clone() {
        let record = lifecycle
            .shared_up(
                main_root,
                &snapshot.repository,
                &name,
                host,
                Duration::from_secs(options.wait_seconds),
            )
            .map_err(lifecycle_failure)?;
        variables.extend(super::super::shared::consumer_variables(
            &lifecycle.root,
            &name,
            &record,
            Some(super::super::proxy::proxy_port()),
        ));
    }
    for component in &mut snapshot.components {
        for (key, value) in &variables {
            component.env.insert(key.clone(), value.clone());
            component.injected_env.insert(key.clone());
        }
    }
    Ok(())
}

pub(in crate::environments) fn run_shared(options: &Options) -> Result<Output, Failure> {
    let usage = || Failure {
        code: "usage",
        message: "env shared needs up|redeploy|destroy|preview <name>, or list".into(),
        next_action: "run `aethyme env --help`".into(),
        exit: exit_status::USAGE,
    };
    let action = options
        .positional
        .first()
        .map(String::as_str)
        .ok_or_else(usage)?;
    let workspace = workspace(options)?;
    let main_root = workspace
        .repo
        .main_root()
        .map_err(|error| environment_failure(error.to_string()))?;
    let repository = crate::gates::git_origin_fingerprint(&workspace.repo);
    let (_, host) =
        super::super::load_host_file().map_err(|error| environment_failure(error.to_string()))?;
    let host = host.value.map_err(|d| environment_failure(d.render()))?;
    let (mut lifecycle, warning) = open(
        "env shared",
        matches!(action, "up" | "redeploy" | "preview"),
    )?;
    let wait = Duration::from_secs(options.wait_seconds);
    let (value, text) = match (action, options.positional.get(1)) {
        ("list", None) => {
            let records: Vec<EnvironmentRecord> = lifecycle
                .store
                .list(Some(&repository))
                .map_err(|error| environment_failure(error.to_string()))?
                .into_iter()
                .filter(|r| matches!(r.owner, super::super::compile::EnvironmentOwner::Ref { .. }))
                .collect();
            let mut text = String::new();
            for record in &records {
                text.push_str(&format!(
                    "  {} {:?} {} at {}\n",
                    record.env_id,
                    record.owner,
                    record.phase.as_str(),
                    record.snapshot.source.commit.as_deref().unwrap_or("?")
                ));
            }
            let shared: Vec<Value> = records
                .iter()
                .map(|r| {
                    json!({
                        "env_id": r.env_id,
                        "owner": r.owner,
                        "phase": r.phase,
                        "deployed_commit": r.snapshot.source.commit,
                    })
                })
                .collect();
            (json!({ "shared": shared }), text)
        }
        ("preview", Some(name)) => {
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
            let context = compile_context(&workspace, &checked.digest);
            let snapshot =
                super::super::shared::preview_snapshot(file, &checked.host, name, &context)
                    .map_err(lifecycle_failure)?;
            let record = lifecycle
                .up(
                    &snapshot,
                    &workspace.worktree_root,
                    Some(&main_root),
                    None,
                    &UpOptions {
                        wait,
                        reconfigure: false,
                        recreate: Vec::new(),
                    },
                )
                .map_err(lifecycle_failure)?;
            let (mut value, mut text) = describe(&lifecycle, &record);
            value["preview"] = json!(true);
            value["shared_name"] = json!(name);
            text.push_str("  isolated preview; serving shared alias is unchanged; use `env down <id>` to remove it\n");
            (value, text)
        }
        ("up", Some(name)) => {
            let record = lifecycle
                .shared_up(&main_root, &repository, name, &host, wait)
                .map_err(lifecycle_failure)?;
            let (mut value, text) = describe(&lifecycle, &record);
            value["deployed_commit"] = json!(record.snapshot.source.commit);
            (value, text)
        }
        ("redeploy", Some(name)) => {
            let outcome = lifecycle
                .shared_redeploy(&main_root, &repository, name, &host, wait, options.force)
                .map_err(lifecycle_failure)?;
            let text = format!("{outcome:?}\n");
            (json!({ "result": outcome }), text)
        }
        ("destroy", Some(name)) => {
            let record = lifecycle
                .shared_destroy(&main_root, &repository, name)
                .map_err(lifecycle_failure)?;
            describe(&lifecycle, &record)
        }
        _ => return Err(usage()),
    };
    let mut value = value;
    value["schema"] = json!(super::super::cli::SHARED_SCHEMA);
    if let Some(warning) = warning {
        value["warning"] = json!(warning);
    }
    Ok((value, text, exit_status::SUCCESS))
}
