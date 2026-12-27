//! Running and controlling the watch service.

use super::*;

// Validate the entire request before opening even a read-only broker snapshot.
pub(super) fn run_service(parsed: &Parsed) -> Result<(), UsageError> {
    if parsed.positional.len() == 3
        && matches!(
            parsed.positional[2].as_str(),
            "activate" | "deactivate" | "status"
        )
    {
        return run_service_control(parsed);
    }
    if parsed.positional.len() != 3 || !matches!(parsed.positional[2].as_str(), "plan" | "install")
    {
        return Err(UsageError::Message(
            "watch pr service requires plan or install --broker-bin <absolute-router>, or activate, deactivate, status".into(),
        ));
    }
    let binary = parsed
        .broker_bin
        .as_deref()
        .filter(|p| p.is_absolute())
        .ok_or_else(|| {
            UsageError::Message("service plan requires --broker-bin <absolute-router>".into())
        })?;
    let seconds = parsed.seconds.unwrap_or(300);
    if !(120..=3600).contains(&seconds) {
        return Err(UsageError::Message(
            "service interval must be 120..3600 seconds".into(),
        ));
    }
    let installing = parsed.positional[2] == "install";
    if installing {
        if parsed.confirm.as_deref().is_none_or(|value| {
            value.len() != 64
                || !value
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        }) {
            return Err(UsageError::Message(
                "service install requires --confirm <exact-plan-digest>".into(),
            ));
        }
        if parsed.read_only_snapshot {
            return Err(read_only_refusal(
                parsed,
                "service installation",
                "broker advanced watch pr service plan --broker-bin <absolute-router> --json",
            ));
        }
        #[cfg(not(target_os = "macos"))]
        return Err(UsageError::Message(
            "service installation is available on macOS only".into(),
        ));
    }
    #[cfg(unix)]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| {
            UsageError::Message("service planning requires an absolute HOME".into())
        })?;
        if !home.is_absolute() || !home.is_dir() {
            return Err(UsageError::Message(
                "service planning requires an existing absolute HOME directory".into(),
            ));
        }
        let mut broker = open_broker(true)?;
        let uuid = broker.store().binding_scope.as_ref()
            .and_then(|scope| scope.repository_uuid.clone())
            .ok_or_else(|| UsageError::Message("service planning requires an existing repository UUID; complete broker repository binding first".into()))?;
        // Read-only identity lookup: this command never creates a UUID or a service.
        // SAFETY: geteuid has no pointer arguments and only reads the effective uid.
        let uid = unsafe { libc::geteuid() };
        let plan = crate::pr_watch_service::Plan::new(
            broker.main_root(),
            &uuid,
            &home,
            binary,
            Path::new("/usr/bin/python3"),
            seconds,
            uid,
        )?;
        #[cfg(target_os = "macos")]
        if installing {
            let confirmation = parsed.confirm.as_deref().ok_or_else(|| {
                UsageError::Message("service installation confirmation disappeared".into())
            })?;
            let created = crate::pr_watch_service_install::install(&plan, confirmation)?;
            if parsed.json {
                out!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "schema": "aethyme.pr-watch-service-install/v1",
                        "plan_digest": plan.digest, "created_files": created,
                        "activation_performed": false, "scheduler_state": "not_observed",
                    }))?
                );
            } else {
                out!(
                    "Service files installed: {} created; plan {}",
                    created.len(),
                    plan.digest
                );
                out!("No activation performed; scheduler state not observed.");
            }
            return Ok(());
        }
        if parsed.json {
            out!("{}", serde_json::to_string_pretty(&plan)?);
        } else {
            out!("macOS PR-watch service plan: {}", plan.digest);
            out!("Repository: {}", plan.repository.display());
            out!("Unit: {}", plan.unit_path.display());
            out!("Helpers: {}", plan.directory.display());
            out!("Interval: {} seconds", plan.interval_seconds);
            out!(
                "Plan only: use explicit install with this digest to create files. Use explicit activate with the installed digest to load the service."
            );
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let (_binary, _seconds) = (binary, seconds);
        Err(UsageError::Message(
            "macOS service planning requires a Unix host".into(),
        ))
    }
}

fn run_service_control(parsed: &Parsed) -> Result<(), UsageError> {
    let action = parsed.positional[2].as_str();
    if action != "status"
        && parsed.confirm.as_deref().is_none_or(|value| {
            value.len() != 64
                || !value
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        })
    {
        return Err(UsageError::Message(
            "service control requires --confirm <installed-plan-digest>".into(),
        ));
    }
    if action != "status" && parsed.read_only_snapshot {
        return Err(read_only_refusal(
            parsed,
            "service control",
            "broker advanced watch pr service status --json",
        ));
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| UsageError::Message("service control requires absolute HOME".into()))?;
        let mut broker = open_broker(true)?;
        let uuid = broker
            .store()
            .binding_scope
            .as_ref()
            .and_then(|scope| scope.repository_uuid.clone())
            .ok_or_else(|| {
                UsageError::Message("service control requires existing repository identity".into())
            })?;
        let report = crate::pr_watch_service_install::lifecycle::control(
            &home,
            &uuid,
            action,
            parsed.confirm.as_deref(),
        )?;
        out!("{}", serde_json::to_string_pretty(&report)?);
        if report["operation_result"] != "acknowledged" {
            return Err(UsageError::Message(
                "service control not acknowledged; inspect status before another mutation".into(),
            ));
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    Err(UsageError::Message(
        "service control is available on macOS only".into(),
    ))
}
