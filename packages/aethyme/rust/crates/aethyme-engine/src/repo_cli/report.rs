//! Inspecting the repository and the engine.

use super::*;

pub(super) fn inspect(repo: &Path, rest: &[String]) -> Result<(), String> {
    let json_output = rest.iter().any(|a| a == "--json-output");
    let mode = rest
        .windows(2)
        .find(|pair| pair[0] == "--mode")
        .map(|pair| pair[1].as_str())
        .unwrap_or("full");
    let map = build_map(repo)?;

    let mut raw = Vec::new();
    match mode {
        "brief" => raw = crate::json::inspect_brief(&map).into_bytes(),
        "structure" => {
            crate::json::write_inspect_structure(&mut raw, &map).map_err(|e| e.to_string())?
        }
        "full" => crate::json::write_repository_map(&mut raw, &map).map_err(|e| e.to_string())?,
        other => return Err(format!("unsupported inspect mode: {other}")),
    }
    let raw = String::from_utf8(raw).map_err(|e| e.to_string())?;

    if json_output {
        println!("{}", pretty_json(&raw));
        return Ok(());
    }
    let payload: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    let snapshot = &payload["snapshot"];
    println!("Root: {}", snapshot["root"].as_str().unwrap_or_default());
    let join = |v: &Value| {
        v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default()
    };
    println!("Languages: {}", join(&snapshot["languages"]));
    println!(
        "Top-level directories: {}",
        join(&snapshot["top_level_dirs"])
    );
    let file_count = snapshot
        .get("file_count")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| {
            snapshot
                .get("files")
                .and_then(Value::as_array)
                .map(|a| a.len() as i64)
                .unwrap_or(0)
        });
    println!("Files: {file_count}");
    if mode == "full" {
        let len = |key: &str| {
            payload
                .get(key)
                .and_then(Value::as_array)
                .map(|a| a.len())
                .unwrap_or(0)
        };
        println!("Symbols: {}", len("symbols"));
        println!("Edges: {}", len("edges"));
    }
    for (key, label) in [
        ("entrypoints", "Entrypoints"),
        ("key_configs", "Key configs"),
    ] {
        if let Some(items) = payload.get(key).and_then(Value::as_array)
            && !items.is_empty()
        {
            println!("{label}: {}", join(&payload[key]));
        }
    }
    if let Some(signals) = payload.get("signals").and_then(Value::as_object)
        && !signals.is_empty()
    {
        println!("Signals:");
        for name in object_key_order(&raw, "signals") {
            let Some(signal) = signals.get(&name) else {
                continue;
            };
            println!(
                "- {}: {} ({})",
                name.replace('_', " "),
                render_number(&signal["score"]),
                signal["level"].as_str().unwrap_or_default(),
            );
        }
    }
    Ok(())
}

pub(super) fn engine_info(rest: &[String]) -> Result<(), String> {
    let json_output = rest.iter().any(|a| a == "--json-output");
    let check = rest.iter().any(|a| a == "--check");
    let repo = rest
        .windows(2)
        .find(|pair| pair[0] == "--repo")
        .map(|pair| PathBuf::from(&pair[1]))
        .unwrap_or_else(|| PathBuf::from("."));
    let repo = repo.canonicalize().unwrap_or(repo);

    let binary = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let version = env!("CARGO_PKG_VERSION");
    let store = store_path(&repo);
    let store_present = store.is_file();
    #[cfg(unix)]
    let daemon_running = {
        let daemon_pidfile = crate::daemon::pidfile_path_for(&repo);
        std::fs::read_to_string(&daemon_pidfile)
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok())
            // SAFETY: `kill` with signal 0 checks for existence and permission
            // without delivering anything, and it takes the pid by value. It
            // dereferences no pointer this crate owns, so the only requirement is
            // a valid i32, which `parse` produced on the line above.
            .map(|pid| unsafe { libc::kill(pid, 0) == 0 })
            .unwrap_or(false)
    };
    #[cfg(not(unix))]
    let daemon_running = false;
    let ready = store_present;

    if json_output {
        println!(
            "{}",
            serde_json::json!({
                "binary": binary,
                "version": version,
                "repo": repo.display().to_string(),
                "graph_store_present": store_present,
                "graph_store_path": store.display().to_string(),
                "daemon_running": daemon_running,
                "ready": ready,
            })
        );
    } else {
        println!("Binary: {binary}");
        println!("Version: {version}");
        println!("Repo: {}", repo.display());
        println!(
            "Graph store: {} ({})",
            if store_present { "present" } else { "missing" },
            store.display()
        );
        println!(
            "Daemon: {}",
            if daemon_running {
                "running"
            } else {
                "not running"
            }
        );
        println!("Ready: {}", if ready { "yes" } else { "no" });
    }
    if check && !ready {
        return Err(format!(
            "engine not ready: graph store missing at {} (run aethyme-engine-cli index --repo <repo>)",
            store.display()
        ));
    }
    Ok(())
}
