//! Planning and running restores.

use super::*;

/// Where `key` (an agent session id, an original path or an archive path)
/// restores from and to.
pub(crate) fn restore_plans(
    environment: &Environment,
    config: &TranscriptsConfig,
    key: &str,
) -> Result<Vec<RestorePlan>, String> {
    let index = Index::open_existing(&environment.host_dir)?;
    let rows = match &index {
        Some(index) => index.find_archives(key)?,
        None => Vec::new(),
    };
    if !rows.is_empty() {
        return Ok(rows
            .into_iter()
            .map(|row| RestorePlan {
                archive: row.archive_path,
                original: row.original_path,
                sha256: Some(row.sha256),
            })
            .collect());
    }
    // Not indexed (archived by another host, or the index was lost): a
    // Codex archive is found by its id, and returns to where Codex keeps a
    // transcript of that name; the zstd frame checksum vouches for it.
    let layout = environment.layout(&TranscriptsConfig {
        providers: vec![Provider::Codex],
        ..config.clone()
    });
    let (Some(archived), Some(sessions)) = (layout.codex_archived(), layout.codex_sessions())
    else {
        return Ok(Vec::new());
    };
    let wanted = key.to_ascii_lowercase();
    let mut plans = Vec::new();
    let entries = match std::fs::read_dir(&archived) {
        Ok(entries) => entries,
        Err(_) => return Ok(Vec::new()),
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(plain) = name.strip_suffix(providers::ARCHIVE_SUFFIX) else {
            continue;
        };
        let matches = providers::session_id_from_file_name(Provider::Codex, name)
            .is_some_and(|id| id == wanted)
            || path == Path::new(key);
        if matches && let Some(original) = providers::codex_session_path_for(&sessions, plain) {
            plans.push(RestorePlan {
                archive: path.clone(),
                original,
                sha256: None,
            });
        }
    }
    plans.sort_by(|a, b| a.archive.cmp(&b.archive));
    Ok(plans)
}

/// Refuse to merge into a transcript whose session may still be writing
/// it. Unknown counts as live.
fn refuse_live_merge<P: OpenFileProbe>(
    plan: &RestorePlan,
    provider: Provider,
    open_root: Option<&Path>,
    probes: &mut Probes<'_, P>,
) -> Result<(), String> {
    let session_id = plan
        .original
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| providers::session_id_from_file_name(provider, name));
    let original = plan.original.display();
    match provider {
        Provider::Claude => {
            let project = plan
                .original
                .parent()
                .and_then(Path::file_name)
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let processes = probes.agents.claude_processes().map_err(|error| {
                format!(
                    "{original} has a newer transcript and a live Claude Code session cannot be ruled out ({error}); retry when the process table can be read"
                )
            })?;
            if agents::claude_session_live(&processes, &project, session_id.as_deref()) {
                return Err(format!(
                    "{original} has a newer transcript and a Claude Code session for its project is running; close that session, then restore"
                ));
            }
        }
        Provider::Codex => {
            let open = match open_root {
                Some(_) => probes.open_files.fresh_state_of(&plan.original),
                None => eligibility::OpenState::Unknown,
            };
            match open {
                eligibility::OpenState::Closed => {}
                eligibility::OpenState::Open => {
                    return Err(format!(
                        "{original} is open in a running process; close that Codex session, then restore"
                    ));
                }
                eligibility::OpenState::Unknown => {
                    return Err(format!(
                        "{original} has a newer transcript and its open-file listing is unavailable; retry later"
                    ));
                }
            }
            let lines = probes.agents.codex_command_lines().map_err(|error| {
                format!(
                    "{original} has a newer transcript and a live Codex session cannot be ruled out ({error}); retry later"
                )
            })?;
            if session_id
                .as_deref()
                .is_some_and(|id| agents::names_session(&lines, id))
            {
                return Err(format!(
                    "{original} has a newer transcript and a Codex process for that session is running; close it, then restore"
                ));
            }
        }
    }
    Ok(())
}

/// Restore every archive `key` names, under the lane lock. A merge into a
/// newer transcript is refused while its session may be live.
pub(crate) fn restore<P: OpenFileProbe>(
    environment: &Environment,
    config: &TranscriptsConfig,
    key: &str,
    probes: &mut Probes<'_, P>,
) -> Result<Vec<Restored>, String> {
    let plans = restore_plans(environment, config, key)?;
    if plans.is_empty() {
        return Err(format!("no archived transcript matches {key}"));
    }
    let Some(_lock) = LaneLock::try_acquire(&environment.host_dir)
        .map_err(|error| format!("cannot take the transcript archive lock: {error}"))?
    else {
        return Err("an archive run is in progress; retry when it finishes".into());
    };
    let index = Index::open(&environment.host_dir)?;
    let layout = environment.layout(&TranscriptsConfig {
        providers: vec![Provider::Codex, Provider::Claude],
        ..config.clone()
    });
    let mut warnings = Vec::new();
    let roots = Roots::open(environment, &layout, &mut warnings);
    let mut restored = Vec::new();
    for plan in &plans {
        let (archive_root, original_root, provider) =
            match (&roots.codex, &roots.claude, &roots.state) {
                (Some(codex), _, _) if codex.contains(&plan.archive) => {
                    let archive = roots
                        .codex_archive
                        .as_ref()
                        .filter(|root| root.contains(&plan.archive))
                        .unwrap_or(codex);
                    (archive, codex, Provider::Codex)
                }
                (_, Some(claude), Some(state)) if state.contains(&plan.archive) => {
                    (state, claude, Provider::Claude)
                }
                _ => {
                    let mut message = format!(
                        "{} is not beneath a validated provider root",
                        plan.archive.display()
                    );
                    if let Some(warning) = warnings.first() {
                        message.push_str(&format!(" ({warning})"));
                    }
                    return Err(message);
                }
            };
        // A newer transcript at the original path means a merge (or the
        // cleanup of an interrupted one): refused while its session may be
        // writing it.
        if std::fs::symlink_metadata(&plan.original).is_ok() {
            let open_root = layout.open_root(provider);
            refuse_live_merge(plan, provider, open_root.as_deref(), probes)?;
        }
        let done = archive::restore_one(
            plan,
            archive_root,
            original_root,
            Some(&index),
            super::super::now_ms(),
        )?;
        super::super::best_effort(index.clear_conflict(&plan.original));
        restored.push(done);
    }
    let mut counters = BTreeMap::new();
    counters.insert("restored".to_string(), restored.len() as u64);
    index.add_counters(&counters)?;
    Ok(restored)
}
