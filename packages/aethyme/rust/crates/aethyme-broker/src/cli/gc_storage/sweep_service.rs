//! The `gc sweep-service` command and its scheduled tick.

use super::*;

#[cfg(target_os = "macos")]
pub(super) fn run_gc_sweep_service(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.read_only_snapshot {
        return Err(UsageError::Message(
            "GC service controls do not accept --read-only-snapshot".into(),
        ));
    }
    if parsed.positional.len() != 2 {
        return Err(UsageError::Message(
            "gc service accepts exactly one action: plan, install, status, refresh, activate, deactivate, or uninstall".into(),
        ));
    }
    let action = parsed.positional[1].as_str();
    match action {
        "plan" => {
            if parsed.confirm.is_some() {
                return Err(UsageError::Message(
                    "gc service plan does not accept --confirm".into(),
                ));
            }
            let plan = crate::gc_sweep_service::service_plan()?;
            // An installation already recorded under this repository's
            // namespace, and whether `install` may replace it.
            let existing = crate::gc_sweep_service::existing_installation_for(&plan)?;
            if parsed.json {
                let mut value = serde_json::to_value(&plan)?;
                if let (Some(object), Some(existing)) = (value.as_object_mut(), existing.clone()) {
                    object.insert("existing_installation".into(), existing);
                }
                out!("{}", serde_json::to_string_pretty(&value)?);
            } else {
                if let Some(existing) = &existing
                    && existing["same_plan"] != true
                {
                    out!(
                        "An installation is recorded for this repository (plan {}, runtime {}, unit {}, scheduler {}).",
                        existing["recorded_plan_digest"]
                            .as_str()
                            .unwrap_or("unreadable"),
                        existing["recorded_runtime_version"]
                            .as_str()
                            .unwrap_or("unknown"),
                        existing["unit_file"].as_str().unwrap_or("unknown"),
                        existing["scheduler_state"].as_str().unwrap_or("unknown")
                    );
                    match existing["replaceable_because"].as_str() {
                        Some(reason) => out!(
                            "  install will archive it beside its directory and replace it: {reason}"
                        ),
                        None => out!(
                            "  install will refuse to replace it: deactivate and uninstall it first"
                        ),
                    }
                }
                out!(
                    "GC sweep service plan {} (generation {})",
                    plan.digest,
                    plan.generation
                );
                out!(
                    "  repository: {} ({})",
                    plan.repository.display(),
                    plan.repository_uuid
                );
                out!(
                    "  immutable runtime: {} + {} ({}, {})",
                    plan.router.display(),
                    plan.engine.display(),
                    plan.runtime_version,
                    plan.runtime_build_identity
                );
                out!("  cadence: every {} seconds", plan.interval_seconds);
                out!(
                    "  unit: {} (install remains inactive)",
                    plan.unit_path.display()
                );
                out!(
                    "  next: aethyme broker gc service install --confirm {}",
                    plan.digest
                );
            }
        }
        "install" => {
            let confirm = service_confirmation(&parsed)?;
            let plan = crate::gc_sweep_service::service_plan()?;
            let installed = crate::gc_sweep_service::install(&plan, confirm)?;
            let result = serde_json::json!({
                "schema": "aethyme.gc-sweep-service-install/v1",
                "action": "install",
                "plan_digest": plan.digest,
                "generation": plan.generation,
                "created_paths": installed,
                "activated": false
            });
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&result)?);
            } else {
                out!(
                    "Installed the exact GC sweep service files; scheduler activation was not performed."
                );
                out!("  plan: {}", plan.digest);
                for path in installed {
                    out!("  created: {}", path.display());
                }
            }
        }
        "refresh" => {
            if parsed.confirm.is_some() {
                return Err(UsageError::Message(
                    "gc service refresh does not accept --confirm".into(),
                ));
            }
            let home = crate::gc_sweep_service::control_home()?;
            let uuid = crate::gc_sweep_service::uuid_for_current_repository()?;
            let outcome = crate::gc_sweep_service::refresh_current(&home, &uuid);
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&outcome)?);
            } else {
                out!(
                    "GC sweep service refresh: {} (scheduler {})",
                    outcome.outcome,
                    outcome.scheduler_state
                );
                if let (Some(previous), Some(current)) =
                    (&outcome.previous_runtime_version, &outcome.runtime_version)
                {
                    out!("  runtime: {previous} -> {current}");
                }
                if let Some(path) = &outcome.archived_to {
                    out!("  previous record archived to {}", path.display());
                }
                if let Some(error) = &outcome.error {
                    out!("  Warning: {error}");
                }
            }
        }
        "status" | "activate" | "deactivate" | "uninstall" => {
            let confirmation = if action == "status" {
                if parsed.confirm.is_some() {
                    return Err(UsageError::Message(
                        "gc service status does not accept --confirm".into(),
                    ));
                }
                None
            } else {
                Some(service_confirmation(&parsed)?)
            };
            let home = crate::gc_sweep_service::control_home()?;
            let uuid = crate::gc_sweep_service::uuid_for_current_repository()?;
            let result = crate::gc_sweep_service::control(&home, &uuid, action, confirmation)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&result)?);
            } else {
                out!("GC sweep service {action}: {}", result);
            }
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown GC service action {other:?}; expected plan, install, status, refresh, activate, deactivate, or uninstall"
            )));
        }
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub(super) fn run_gc_sweep_service(_parsed: Parsed) -> Result<(), UsageError> {
    Err(UsageError::Message(
        "per-repository scheduled GC services are supported only on macOS".into(),
    ))
}

#[cfg(any(target_os = "macos", test))]
pub(in super::super) fn service_confirmation(parsed: &Parsed) -> Result<&str, UsageError> {
    let confirm = parsed.confirm.as_deref().ok_or_else(|| {
        UsageError::Message("GC service state changes require --confirm <plan-sha256>".into())
    })?;
    if confirm.len() != 64
        || !confirm
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(UsageError::Message(
            "GC service --confirm must be a 64-character lowercase SHA-256".into(),
        ));
    }
    Ok(confirm)
}

#[cfg(target_os = "macos")]
pub(super) fn preflight_managed_gc_tick(
    parsed: &Parsed,
) -> Result<Option<crate::gc_sweep_service::ManagedTick>, UsageError> {
    if !crate::gc_sweep_service::managed_tick_requested() {
        return Ok(None);
    }
    if parsed.positional.as_slice() != ["sweep"]
        || !parsed.json
        || parsed.read_only_snapshot
        || parsed.confirm.is_some()
        || parsed.include_active_gate_cache
        || parsed.full_scan
        || parsed.detail
    {
        return Err(UsageError::Message(
            "managed GC service accepts only the fixed `broker gc sweep --json` invocation".into(),
        ));
    }
    // Before the first access to the repository or its pool volumes, so a
    // tick that blocks there is reported instead of silent.
    crate::gc_sweep_service::record_tick_started();
    let preflight = (|| -> Result<Option<crate::gc_sweep_service::ManagedTick>, UsageError> {
        let cwd = std::env::current_dir()
            .map_err(|error| UsageError::Message(format!("cannot resolve cwd: {error}")))?;
        let snapshot = Broker::open_snapshot(&cwd)?;
        crate::gc_sweep_service::preflight_managed_tick(&snapshot).map_err(|error| {
            UsageError::Message(format!("managed GC tick preflight refused: {error}"))
        })
    })();
    if let Err(error) = &preflight {
        // The service's output goes to /dev/null: leave the refusal on disk.
        let message = match error {
            UsageError::Message(message) | UsageError::Exit { message, .. } => message.as_str(),
            UsageError::Help | UsageError::SilentExit(_) => "managed GC tick preflight refused",
        };
        crate::gc_sweep_service::record_tick_failure(message);
    }
    preflight
}
