use super::*;

/// Choose the copy, read the env file and identities, resolve the argv and
/// compute the key.
pub fn plan(
    entry: &Entry,
    caller: &Caller,
    checkouts: &dyn Checkouts,
) -> Result<Plan, Box<PlanFailure>> {
    let started = Instant::now();
    let lenient = entry.mode == Mode::Direct;
    let mut phases: BTreeMap<&'static str, u64> = BTreeMap::new();
    let mut notes: Vec<String> = Vec::new();
    let mut key_complete = true;
    let fail = |code: &'static str, message: String, phases: &BTreeMap<&'static str, u64>| {
        Box::new(PlanFailure {
            code,
            message,
            phases_ms: phases.clone(),
        })
    };

    let phase = Instant::now();
    let copy = choose_copy(entry, caller, checkouts, lenient);
    phases.insert("copy_choice", elapsed_ms(phase));
    let copy = copy.map_err(|(code, message)| fail(code, message, &phases))?;
    if let Some(note) = &copy.note {
        notes.push(note.clone());
        key_complete = false;
    }

    let map = |path: &Path| -> PathBuf {
        match (copy.kind, &copy.stable_root, &copy.session_worktree) {
            (CopyKind::Worktree, Some(stable), Some(worktree)) => path
                .strip_prefix(stable)
                .map(|relative| worktree.join(relative))
                .unwrap_or_else(|_| path.to_path_buf()),
            _ => path.to_path_buf(),
        }
    };

    let cwd = entry
        .cwd
        .as_deref()
        .map(map)
        .unwrap_or_else(|| caller.cwd.clone());
    if !cwd.is_dir() {
        return Err(fail(
            "missing_cwd",
            format!("working directory {} does not exist", cwd.display()),
            &phases,
        ));
    }

    let phase = Instant::now();
    let env_file = entry.env_file.as_deref().map(map);
    let (env_file_identity, env_file_values) = match &env_file {
        Some(path) => {
            let bytes = std::fs::read(path).map_err(|error| {
                fail(
                    "env_file_unreadable",
                    format!("{}: {error}", path.display()),
                    &phases,
                )
            })?;
            let text = String::from_utf8(bytes.clone()).map_err(|_| {
                fail(
                    "env_file_invalid",
                    format!("{} is not UTF-8", path.display()),
                    &phases,
                )
            })?;
            let values = super::super::envfile::parse(&text).map_err(|error| {
                fail(
                    "env_file_invalid",
                    format!("{}: {error}", path.display()),
                    &phases,
                )
            })?;
            let mut message = b"env-file-v1\0".to_vec();
            message.extend_from_slice(&bytes);
            (Some(secret::hmac_hex(&caller.key_secret, &message)), values)
        }
        None => (None, Vec::new()),
    };
    phases.insert("env_file", elapsed_ms(phase));

    let phase = Instant::now();
    let source = entry.source.as_deref().map(map);
    let mut cache_hits = copy.identity_cache_hits;
    let source_identity = match (copy.kind, &source) {
        (CopyKind::Stable, Some(_)) if copy.stable_source_identity.is_some() => {
            copy.stable_source_identity.clone()
        }
        (CopyKind::Worktree, Some(_)) if copy.worktree_source_identity.is_some() => {
            copy.worktree_source_identity.clone()
        }
        (kind, Some(path)) => {
            // Only the stable copy's identity is cached, and only in direct
            // mode: an unstaged edit changes none of the cache's markers.
            let cache = (lenient && kind == CopyKind::Stable)
                .then_some(caller.identity_cache.as_deref())
                .flatten();
            match identity::tree_identity_cached(path, &caller.limits, cache) {
                Ok((identity, hit)) => {
                    cache_hits += u64::from(hit);
                    Some(identity)
                }
                Err(message) if lenient => {
                    notes.push(format!(
                        "source identity left out of the key (direct mode continues): {message}"
                    ));
                    key_complete = false;
                    None
                }
                Err(message) => return Err(fail("source_identity_failed", message, &phases)),
            }
        }
        (_, None) => None,
    };
    phases.insert("source_identity", elapsed_ms(phase));
    phases.insert("source_identity_cache_hits", cache_hits);

    let phase = Instant::now();
    let declared: Vec<String> = entry
        .argv
        .iter()
        .map(|element| {
            if Path::new(element).is_absolute() {
                map(Path::new(element)).to_string_lossy().into_owned()
            } else {
                element.clone()
            }
        })
        .collect();
    let resolution = resolve(&ResolveInput {
        argv: &declared,
        cwd: &cwd,
        path_env: caller.path_env.as_deref(),
        npm_cache: caller.npm_cache.as_deref(),
        allow_cached: entry.allow_cached,
    });
    phases.insert("resolve", elapsed_ms(phase));

    let environment = server_environment(
        entry.env_inherit,
        &entry.env_allow,
        &caller.env,
        &env_file_values,
        resolution.node_path.as_deref(),
    );
    let environment_names = environment
        .iter()
        .map(|(name, _)| name.to_string_lossy().into_owned())
        .collect();

    let phase = Instant::now();
    let copy_root = copy.copy_root().map(Path::to_path_buf);
    let lockfile_identity = identity::lockfile_digest(copy_root.as_deref().unwrap_or(&cwd));
    let key = compute_key(&KeyInputs {
        entry,
        caller,
        copy_root: copy_root.as_deref(),
        resolution: &resolution,
        cwd: &cwd,
        env_file_identity: env_file_identity.as_deref(),
        source_identity: source_identity.as_deref(),
        lockfile_identity: lockfile_identity.as_deref(),
        environment: &environment,
        source: source.as_deref(),
    })
    .map_err(|message| fail("entry_directory_identity_failed", message, &phases))?;
    phases.insert("key", elapsed_ms(phase));
    phases.insert("total", elapsed_ms(started));
    Ok(Plan {
        name: entry.name.clone(),
        scope: entry.scope,
        mode: entry.mode,
        transport: entry.transport,
        flavour: entry.flavour.clone(),
        copy,
        cwd,
        env_file,
        env_file_identity,
        env_inherit: entry.env_inherit,
        env_allow: entry.env_allow.clone(),
        environment_names,
        environment: EnvValues(environment),
        source,
        source_identity,
        lockfile_identity,
        resolution,
        key_short: key[..12].to_string(),
        key,
        key_complete,
        notes,
        phases_ms: phases,
    })
}
