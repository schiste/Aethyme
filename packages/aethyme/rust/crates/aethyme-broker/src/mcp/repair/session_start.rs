use super::*;

/// `[mcp] repair_on_session_start` in `<host>/settings.toml`; off when the
/// file is absent or does not say `true`.
pub fn repair_on_session_start(host: &Path) -> Result<bool, String> {
    let text = match std::fs::read_to_string(host.join(SETTINGS_FILE)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.to_string()),
    };
    let table: toml::Table = toml::from_str(&text)
        .map_err(|_| format!("{} is not valid TOML", host.join(SETTINGS_FILE).display()))?;
    match table
        .get("mcp")
        .and_then(|mcp| mcp.get("repair_on_session_start"))
    {
        None => Ok(false),
        Some(toml::Value::Boolean(on)) => Ok(*on),
        Some(_) => Err("mcp.repair_on_session_start must be true or false".into()),
    }
}

/// The host entries that are managed (host file only, no repository, no
/// Git discovery).
pub fn host_match_set(host_file: Option<PathBuf>) -> MatchSet {
    let sources = super::super::config::Sources {
        host_file,
        repository: None,
        trusted_digests: Vec::new(),
    };
    MatchSet::from_loaded(&super::super::config::load(
        &sources,
        &super::super::checkouts::GitCheckouts,
        None,
    ))
}

/// The session-start hook's repair: `--apply --auto` on the user-level
/// Codex TOML configuration only, within [`SESSION_START_BUDGET`] (the
/// managed list, the target and every file start inside it), and only when
/// the owner turned `mcp.repair_on_session_start` on. The JSON files are
/// left to an explicit `repair --apply`: their applications rewrite them
/// from memory. `None` on a no-op (the hook stays silent); one line when
/// something was repaired.
pub fn session_start_notice() -> Option<String> {
    let started = Instant::now();
    let deadline = started + SESSION_START_BUDGET;
    let host = super::super::host_directory()?;
    if !repair_on_session_start(&host).unwrap_or(false) {
        return None;
    }
    let set = host_match_set(Some(host.join("services.toml")));
    if set.is_empty() || Instant::now() + WORST_CASE_PER_FILE > deadline {
        return None;
    }
    // No repository discovery and no Git: only the TOML file is a target.
    let locations = Locations::discover(None, None, None);
    let targets = locations.targets(Some("codex"));
    let report = run(
        &set,
        &targets,
        &locations,
        &Options {
            apply: true,
            auto: true,
            deadline: Some(deadline),
            backup_dir: host.join(BACKUP_DIRECTORY),
            aethyme: super::super::intercept::aethyme_target().ok()?,
        },
    );
    record(&host, &report, elapsed_ms(started));
    (report.repaired > 0).then(|| {
        format!(
            "Aethyme: repaired {} managed MCP server entr{} in agent configuration to start \
             through `aethyme mcp connect`; it takes effect at the next agent start.",
            report.repaired,
            if report.repaired == 1 { "y" } else { "ies" }
        )
    })
}
