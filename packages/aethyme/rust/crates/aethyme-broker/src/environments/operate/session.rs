//! Opening a lifecycle and describing records.

use crate::environments::cli::{Failure, Options, environment_failure};
use crate::environments::lifecycle::{Lifecycle, LifecycleError, RESERVATION_GRANT, read_grant};
use crate::environments::logs::environments_directory;
use crate::environments::store::{EnvironmentRecord, EnvironmentStore};
use crate::environments::supervisor;
use crate::exit_status;
use serde_json::{Value, json};

pub(super) fn lifecycle_failure(error: LifecycleError) -> Failure {
    let code = error.code();
    let next_action = match &error {
        LifecycleError::ReconfigureRequired { .. } => "rerun with --reconfigure".to_string(),
        LifecycleError::RecreateRequired { components, .. } => format!(
            "rerun with {} to confirm the data loss, or keep those components unchanged",
            components
                .iter()
                .map(|c| format!("--recreate {c}"))
                .collect::<Vec<_>>()
                .join(" ")
        ),
        LifecycleError::WrongPhase { next, .. } => next.clone(),
        LifecycleError::NotApproved(refusal) => refusal.next_action.clone(),
        LifecycleError::NotActive { env_id, .. } => {
            format!("run `aethyme env wake {env_id}` (or `aethyme env up`) first")
        }
        LifecycleError::Resources(_) if code == "capacity_timeout" => {
            "raise --wait, park or destroy another environment in the pool, or raise the pool limit"
                .into()
        }
        _ => "run `aethyme env status <id>` and `aethyme env logs <id>` for the failing component"
            .into(),
    };
    Failure {
        code,
        message: error.to_string(),
        next_action,
        exit: match code {
            "not_found"
            | "wrong_phase"
            | "not_active"
            | "reconfigure_required"
            | "recreate_required"
            | "capacity_timeout"
            | "environment_commands_not_approved"
            | "environment_approval_policy_unreadable" => exit_status::REFUSED,
            _ => exit_status::FAILED,
        },
    }
}

/// Open the lifecycle on the default host paths. `holder_pid` is the
/// supervisor's when one could be started: it renews the leases, so they
/// are not reclaimed when this short-lived command exits.
pub(super) fn open(
    actor: &str,
    ensure_supervisor: bool,
) -> Result<(Lifecycle, Option<String>), Failure> {
    let root = environments_directory()
        .ok_or_else(|| environment_failure("host state directory is unavailable".into()))?;
    let mut warning = None;
    let holder_pid = if ensure_supervisor {
        match std::env::current_exe().and_then(|exe| supervisor::ensure_running(&root, &exe)) {
            Ok(status) => status.pid.map(|pid| pid as u32),
            Err(error) => {
                warning = Some(format!(
                    "no supervisor ({error}); leases are not renewed in the background, so the reservation expires after an hour unless a later env command renews it"
                ));
                None
            }
        }
    } else {
        None
    };
    let store =
        EnvironmentStore::open_default().map_err(|error| environment_failure(error.to_string()))?;
    let coordinator = crate::resources::HostResourceCoordinator::open_default()
        .map_err(|error| environment_failure(error.to_string()))?;
    Ok((
        Lifecycle {
            store,
            coordinator,
            root,
            holder_pid,
            hook_timeout: super::super::exec::DEFAULT_HOOK_TIMEOUT,
            actor: actor.into(),
        },
        warning,
    ))
}

pub(super) fn describe(lifecycle: &Lifecycle, record: &EnvironmentRecord) -> (Value, String) {
    let grant = read_grant(&lifecycle.root, &record.env_id, RESERVATION_GRANT);
    let urls = super::super::lifecycle::component_urls(&lifecycle.root, record);
    let mut ports = serde_json::Map::new();
    let mut variables = serde_json::Map::new();
    if let Some(grant) = &grant {
        // Only components the environment runs: an optional component left
        // out keeps its port reserved but is not reported (E20).
        let runs = |key: &str| {
            record.snapshot.components.iter().any(|c| {
                c.port_key.as_deref() == Some(key)
                    || c.extra_port_keys.iter().any(|extra| extra == key)
            })
        };
        for allocation in grant.lease.allocations.iter().filter(|a| runs(&a.key)) {
            if let Some(component) = allocation.key.strip_prefix("port_") {
                ports.insert(component.into(), json!(allocation.value));
                let suffix = super::super::validate::env_suffix(component);
                variables.insert(
                    format!("AETHYME_ENV_PORT_{suffix}"),
                    json!(allocation.value),
                );
                if let Some(url) = urls.get(component) {
                    variables.insert(format!("AETHYME_ENV_URL_{suffix}"), json!(url));
                }
            }
        }
    }
    variables.insert("AETHYME_ENV_ID".into(), json!(record.env_id));
    if let Some(namespace) = &record.namespace {
        variables.insert("AETHYME_ENV_NAMESPACE".into(), json!(namespace));
        variables.insert(
            "AETHYME_ENV_COMPOSE_PROJECT".into(),
            json!(super::super::drivers::project_name(namespace)),
        );
    }
    let mut text = format!(
        "environment {} ({}) is {}\n",
        record.env_id,
        record.profile,
        record.phase.as_str()
    );
    for (component, url) in &urls {
        text.push_str(&format!("  {component}: {url}\n"));
    }
    let value = json!({
        "env_id": record.env_id,
        "profile": record.profile,
        "phase": record.phase,
        "namespace": record.namespace,
        "parked_at": record.parked_at,
        "units_to_wake": record.snapshot.units,
        "pool": record.snapshot.pool.as_ref().map(|pool| json!({"name": pool.name, "limit": pool.limit})),
        "ports": ports,
        "urls": urls,
        "variables": variables,
        "last_error": record.last_error,
    });
    (value, text)
}

pub(super) fn required_id(options: &Options) -> Result<String, Failure> {
    options.positional.first().cloned().ok_or_else(|| Failure {
        code: "usage",
        message: "an environment id is required".into(),
        next_action: "pass an id from `aethyme env list`".into(),
        exit: exit_status::USAGE,
    })
}
