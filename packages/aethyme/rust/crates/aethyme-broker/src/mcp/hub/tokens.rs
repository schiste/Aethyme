use super::*;

/// `<hub dir>/tokens/<hub pid>`: this hub's token files.
pub(super) fn hub_tokens(directory: &Path) -> PathBuf {
    directory
        .join(TOKENS_DIRECTORY)
        .join(std::process::id().to_string())
}

/// An empty private (0700) directory for one upstream's token file.
pub(super) fn fresh_token_directory(hub: &Arc<Hub>, upstream: &Upstream) -> io::Result<PathBuf> {
    let directory = hub_tokens(&hub.config.paths.directory).join(&upstream.key_short);
    remove_token_directory(hub, upstream);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)?;
    // `recursive` leaves an existing parent's mode alone; set ours.
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
    // The owner, so a later hub removes these only once this one is dead.
    let owner = hub_tokens(&hub.config.paths.directory).join(TOKEN_OWNER_FILE);
    if !owner.exists() {
        let record = TokenOwner {
            pid: std::process::id(),
            started: hub.started.clone(),
        };
        fs::write(
            &owner,
            serde_json::to_vec(&record).map_err(io::Error::other)?,
        )?;
    }
    Ok(directory)
}

pub(super) fn remove_token_directory(hub: &Arc<Hub>, upstream: &Upstream) {
    let directory = hub_tokens(&hub.config.paths.directory).join(&upstream.key_short);
    if directory.exists() {
        crate::warn_unrecorded(
            "remove an MCP token directory",
            fs::remove_dir_all(&directory),
        );
    }
}

/// Remove the token directories of hubs proven dead (any build), by the
/// same owner rule as upstream records: the recorded pid and start time.
/// An owner that runs or cannot be judged keeps its directory; one without
/// a readable owner record is removed only once older than a day.
pub(crate) fn sweep_token_directories(directory: &Path) {
    let Ok(entries) = fs::read_dir(directory.join(TOKENS_DIRECTORY)) else {
        return;
    };
    for entry in entries.flatten() {
        let owner = fs::read(entry.path().join(TOKEN_OWNER_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<TokenOwner>(&bytes).ok());
        let dead = match owner {
            Some(owner) => liveness(owner.pid, &owner.started) == Liveness::Dead,
            None => fs::metadata(entry.path())
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age > STALE_RECORD),
        };
        if dead {
            crate::warn_unrecorded(
                "sweep an MCP token directory",
                fs::remove_dir_all(entry.path()),
            );
        }
    }
}
