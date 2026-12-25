//! Storage status as text.

use super::*;

pub(super) fn status(json_output: bool) -> u8 {
    let Some(host_state) = crate::host_state::default_host_state_dir() else {
        eprintln!("Error: the host state directory cannot be resolved");
        return crate::exit_status::ENVIRONMENT;
    };
    let value = status_value(&host_state);
    if json_output {
        println!("{value}");
        return crate::exit_status::SUCCESS;
    }
    if value["updated_at_ms"].as_u64().unwrap_or(0) == 0 {
        println!("storage: not measured yet (the worker starts with the next broker command)");
    }
    if let Some(error) = value["budget_error"].as_str() {
        println!("Warning: {error}; default storage budgets in use");
    }
    match value["artifact_max_age"]["max_age_hours"].as_u64() {
        Some(0) | None => println!("artifact max age: off"),
        Some(hours) => {
            let over: Vec<&str> = value["artifact_max_age"]["classes"]
                .as_object()
                .map(|classes| {
                    classes
                        .iter()
                        .filter(|(_, entry)| entry["within"] == json!(false))
                        .map(|(class, _)| class.as_str())
                        .collect()
                })
                .unwrap_or_default();
            if over.is_empty() {
                println!("artifact max age: {hours}h, every class within it");
            } else {
                println!(
                    "artifact max age: {hours}h; older artifacts still in: {}",
                    over.join(", ")
                );
            }
        }
    }
    for data in ["recovery_archives", "gate_caches"] {
        let placement = &value["placement"][data];
        if placement["configured"] == "storage" || !placement["fallback"].is_null() {
            println!(
                "placement: {data} configured {}, placed {}{}",
                placement["configured"].as_str().unwrap_or("?"),
                placement["placed"].as_str().unwrap_or("?"),
                placement["fallback"]
                    .as_str()
                    .map_or_else(String::new, |why| format!(
                        " (Warning: fell back to the host: {why})"
                    )),
            );
        }
    }
    // Roots and one total first.
    let total: u64 = value["classes"]
        .as_object()
        .map(|classes| {
            classes
                .values()
                .filter_map(|entry| entry["bytes"].as_u64())
                .sum()
        })
        .unwrap_or(0);
    println!(
        "storage: {} measured across {} root(s)",
        human(total),
        value["roots"].as_array().map_or(0, Vec::len)
    );
    if let Some(roots) = value["roots"].as_array() {
        for root in roots {
            println!(
                "  {:<14} {}  {} of {}  free {}",
                root["kind"].as_str().unwrap_or("?"),
                root["path"].as_str().unwrap_or("?"),
                human(root["bytes"].as_u64().unwrap_or(0)),
                human(root["budget_bytes"].as_u64().unwrap_or(0)),
                root["free_bytes"]
                    .as_u64()
                    .map_or_else(|| "unknown".to_string(), human)
            );
        }
    }
    if let Some(classes) = value["classes"].as_object() {
        for (class, entry) in classes {
            if class == "session_scratch" {
                println!(
                    "{class:<24} {} in {} director(ies), {} kept, {} freed  (removed with their session)",
                    human(entry["bytes"].as_u64().unwrap_or(0)),
                    entry["directories"].as_u64().unwrap_or(0),
                    entry["kept"].as_u64().unwrap_or(0),
                    human(entry["bytes_freed_total"].as_u64().unwrap_or(0)),
                );
                continue;
            }
            if class == "checkouts" {
                println!(
                    "{class:<24} {} folder(s), {} closed, {} closed holding regenerable directories, {} freed by strip; today {} created, {} retired  (counts only)",
                    entry["folders"].as_u64().unwrap_or(0),
                    entry["closed_folders"].as_u64().unwrap_or(0),
                    entry["closed_with_regenerable"].as_u64().unwrap_or(0),
                    human(entry["bytes_freed_by_strip"].as_u64().unwrap_or(0)),
                    entry["sessions_created_today"].as_u64().unwrap_or(0),
                    entry["checkouts_retired_today"].as_u64().unwrap_or(0),
                );
                if let Some(repositories) = entry["repositories"].as_object() {
                    for counts in repositories.values() {
                        if counts["open_checkouts"].as_u64().unwrap_or(0) == 0 {
                            continue;
                        }
                        let estimate = counts["estimated_checkout_bytes"].as_u64().map_or_else(
                            || "unmeasured".to_string(),
                            |bytes| format!("~{}", human(bytes)),
                        );
                        println!(
                            "  {}: {} of dependency directories in {} open checkout(s) (estimate, {} measured)",
                            counts["worktree_root"].as_str().unwrap_or("?"),
                            estimate,
                            counts["open_checkouts"].as_u64().unwrap_or(0),
                            counts["sampled_checkouts"].as_u64().unwrap_or(0),
                        );
                    }
                }
                continue;
            }
            let budget = entry["budget_bytes"]
                .as_u64()
                .map_or_else(|| "-".to_string(), human);
            println!(
                "{class:<24} {:>10}  budget {:>10}  reclaimable {:>10}{}",
                human(entry["bytes"].as_u64().unwrap_or(0)),
                budget,
                human(entry["reclaimable_bytes"].as_u64().unwrap_or(0)),
                entry["why_not"]
                    .as_str()
                    .map(|why| format!("  ({why})"))
                    .unwrap_or_default()
            );
        }
    }
    let staging = &value["classes"]["recovery_archives_by_location"]["unfinished_staging"];
    if staging["directories"].as_u64().unwrap_or(0) > 0 {
        println!(
            "unfinished archive staging: {} director(ies), {} measured (see `aethyme storage archives`)",
            staging["directories"],
            human(staging["bytes"].as_u64().unwrap_or(0))
        );
    }
    if let Some(over) = value["over_budget"].as_array() {
        for entry in over {
            println!(
                "over budget: {} {} > {}",
                entry[0].as_str().unwrap_or("?"),
                human(entry[1].as_u64().unwrap_or(0)),
                human(entry[2].as_u64().unwrap_or(0))
            );
        }
    }
    let host_temp = super::super::host_temp::Reading::load(&host_state);
    for root in &host_temp.roots {
        let growth = host_temp
            .growth(root.kind, super::super::now_ms())
            .map(|(bytes, hours)| {
                let sign = if bytes < 0 { "-" } else { "+" };
                format!(", {sign}{} in {hours} h", human(bytes.unsigned_abs()))
            })
            .unwrap_or_default();
        println!(
            "host temp: {} holds {}{} in {}{} entries{growth}, free {}  (not Aethyme's; never deleted)",
            root.kind.label(),
            if root.partial { "at least " } else { "" },
            human(root.bytes),
            root.entries,
            if root.entries_capped { "+" } else { "" },
            root.free_bytes.map_or_else(|| "unknown".to_string(), human),
        );
    }
    let expiry = &value["archive_expiry"];
    println!(
        "archive age expiry: paused {} time(s), {} notice(s) restarted{}",
        expiry["paused_total"].as_u64().unwrap_or(0),
        expiry["notices_reset_total"].as_u64().unwrap_or(0),
        expiry["last_pass_paused"]
            .as_str()
            .map_or_else(String::new, |why| format!(
                "; last pass paused ({why}), {} notice(s) restarted",
                expiry["last_pass_notices_reset"].as_u64().unwrap_or(0)
            ))
    );
    if let Some(archives) = value["unlanded_archives"].as_array()
        && !archives.is_empty()
    {
        let first: Vec<&str> = archives.iter().filter_map(Value::as_str).take(5).collect();
        println!(
            "kept over budget, work not landed: {} archive(s), e.g. {}{}",
            archives.len(),
            first.join(", "),
            if archives.len() > 5 { ", ..." } else { "" }
        );
    }
    crate::exit_status::SUCCESS
}

/// One kept-at-age archive: its session, how to restore it and how to
/// dismiss it.
pub(super) fn unlanded_at_age_line(host_state: &Path, id: &str) -> String {
    let manifest: Option<Value> = archive_path(host_state, id)
        .ok()
        .and_then(|path| std::fs::read(path.join("manifest.json")).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let session = manifest
        .as_ref()
        .and_then(|manifest| manifest.get("session_id"))
        .and_then(Value::as_i64)
        .map_or_else(
            || "session unknown".to_string(),
            |id| format!("session {id}"),
        );
    let restore = manifest
        .as_ref()
        .and_then(|manifest| manifest.get("worktree_path"))
        .and_then(Value::as_str)
        .map_or_else(
            || "restore: see the archive's README.md".to_string(),
            |path| {
                format!(
                    "restore: {}",
                    crate::broker::restore_command(Path::new(path))
                )
            },
        );
    format!(
        "recovery archive {id} ({session}) holds unlanded work; {restore}; dismiss: aethyme storage keep-archive {id} --dismiss"
    )
}
