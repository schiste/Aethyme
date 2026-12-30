//! What the command prints.

use super::*;

pub(super) fn render_plan(
    plan: &UpdatePlan,
    json: bool,
    detailed: bool,
    saved_to: Option<&Path>,
    fetch: &ManifestFetch,
) -> Result<(), String> {
    if json {
        let mut document =
            serde_json::to_value(plan).map_err(|error| format!("encode update plan: {error}"))?;
        // Machine callers get the provenance as data, not as a sentence
        // appended to a field they were parsing.
        if let Some(object) = document.as_object_mut() {
            object.insert(
                "manifest_age_seconds".into(),
                serde_json::json!(fetch.age_seconds),
            );
            object.insert(
                "manifest_from_cache".into(),
                serde_json::json!(fetch.source != update_cache::ManifestSource::Network),
            );
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&document)
                .map_err(|error| format!("encode update plan: {error}"))?
        );
        return Ok(());
    }
    if detailed {
        println!("Aethyme update plan");
        println!("  Current:      {}", plan.current_version);
        println!(
            "  Target:       {} ({})",
            plan.target_version,
            plan.channel.as_str()
        );
        println!("  Installation: {:?}", plan.installation.method);
        println!("  Manifest:     {}", plan.manifest_sha256);
        println!("  Archive:      {}", plan.archive.archive);
        println!("  Action:       {:?}", plan.action);
        if let Some(path) = saved_to {
            println!("  Reviewed plan: {}", path.display());
            println!(
                "Next: aethyme update execute --confirm {}",
                plan.manifest_sha256
            );
        } else if let Some(command) = &plan.recommended_command {
            println!("Next: {command}");
        }
    } else {
        println!(
            "Aethyme {} ({:?}); {} {} -> {:?}",
            plan.current_version,
            plan.installation.method,
            plan.channel.as_str(),
            plan.target_version,
            plan.action
        );
        if let Some(command) = &plan.recommended_command {
            println!("Next: {command}");
        }
    }
    // Last line, and only when the answer is not live: a verdict that rests on
    // old bytes must say so where the verdict is still on screen.
    if let Some(note) = fetch.freshness_note() {
        println!("({note}; --refresh to re-ask)");
    }
    Ok(())
}

pub(super) fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}

pub(super) fn render_execution(report: &UpdateExecutionReport, json: bool) -> Result<(), String> {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(report)
                .map_err(|error| format!("encode update result: {error}"))?
        );
    } else {
        println!(
            "Updated Aethyme to {} ({})",
            report.installed_version, report.installed_target
        );
        println!("  Router: {}", report.router_path.display());
        println!("  Engine: {}", report.engine_path.display());
        if let Some(path) = &report.rollback_bundle {
            println!("  Rollback bundle: {}", path.display());
        }
        println!("  Quick test: passed");
        println!("  Signature: {}", report.signature_verification);
        for outcome in &report.gc_service_refresh {
            let uuid = outcome["repository_uuid"].as_str().unwrap_or("unknown");
            let result = outcome["outcome"].as_str().unwrap_or("unknown");
            // Only the GC services report without naming themselves.
            let name = match outcome["service"].as_str() {
                Some(service) => service.to_string(),
                None => format!("GC service {uuid}"),
            };
            match outcome["error"].as_str() {
                Some(error) => println!("  Warning: {name}: {result}: {error}"),
                None => println!("  {name}: {result}"),
            }
            if let Some(next) = outcome["next_action"].as_str() {
                println!("  Next for {name}: {next}");
            }
            if let Some(bundle) = outcome["kept_bundle"].as_str()
                && outcome["service"].is_null()
            {
                println!(
                    "  Kept runtime bundle {bundle} for GC service {uuid} ({result}): launchd may still run it; the next update or `aethyme broker gc service refresh` releases it"
                );
            }
        }
        println!("Next: {}", report.repository_next_action);
    }
    Ok(())
}

pub(super) fn repository_upgrade_next_action() -> String {
    "in each enrolled repository, run `aethyme upgrade plan`, review it, then confirm `aethyme upgrade apply` if required".into()
}
