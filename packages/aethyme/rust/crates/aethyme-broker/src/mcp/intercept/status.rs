use super::*;

/// Where one launcher resolves on `PATH`.
#[derive(Debug, Clone, Serialize)]
pub struct ToolOrder {
    pub name: String,
    /// Index of the first `PATH` entry that is the shim directory.
    pub shim_index: Option<usize>,
    /// Index of the first `PATH` entry with the real tool.
    pub real_index: Option<usize>,
    pub ahead: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct InterceptStatus {
    pub installed: bool,
    pub shim_dir: PathBuf,
    pub directory_exists: bool,
    pub match_file: PathBuf,
    /// `absent`, `current`, `stale` (the managed list changed since) or a
    /// corruption code.
    pub match_file_state: String,
    /// Every shim exists and points at an executable, and the match file is
    /// current.
    pub complete: bool,
    pub missing_shims: Vec<String>,
    pub broken_shims: Vec<String>,
    pub on_path: bool,
    /// On `PATH` before every real launcher that is on it.
    pub ahead_of_real_tools: bool,
    pub tools: Vec<ToolOrder>,
    pub path_line: String,
    /// Recorded hand-offs and errors, per outcome.
    pub counters: BTreeMap<String, u64>,
}

/// Interception state against the current managed list and `PATH`.
pub fn status(host: &Path, set: &MatchSet, path_env: Option<&OsStr>) -> InterceptStatus {
    let match_file = match_file_path(host);
    let (installed, parsed) = match std::fs::read(&match_file) {
        Ok(bytes) => (true, Some(parse_match_file(&bytes))),
        Err(_) => (false, None),
    };
    let shim_dir = parsed
        .as_ref()
        .and_then(|parsed| parsed.as_ref().ok())
        .and_then(|file| file.shim_dir.clone())
        .unwrap_or_else(|| default_shim_dir(host));
    let match_file_state = match &parsed {
        None => "absent".to_string(),
        Some(Err(code)) => (*code).to_string(),
        Some(Ok(file)) if file.set == *set => "current".to_string(),
        Some(Ok(_)) => "stale".to_string(),
    };
    let directory_exists = shim_dir.is_dir();
    let names = shim_names(set);
    let mut missing_shims = Vec::new();
    let mut broken_shims = Vec::new();
    for name in &names {
        let path = shim_dir.join(name);
        match std::fs::symlink_metadata(&path) {
            Err(_) => missing_shims.push(name.clone()),
            Ok(metadata) if !metadata.file_type().is_symlink() || !is_executable_file(&path) => {
                broken_shims.push(name.clone());
            }
            Ok(_) => {}
        }
    }
    let shim_canonical = canonical(&shim_dir);
    let self_exe = std::env::current_exe()
        .ok()
        .and_then(|path| path.canonicalize().ok());
    let dirs: Vec<PathBuf> = path_env
        .map(|value| std::env::split_paths(value).collect())
        .unwrap_or_default();
    let shim_index = shim_canonical.as_ref().and_then(|shim| {
        dirs.iter()
            .position(|dir| canonical(dir).as_ref() == Some(shim))
    });
    let tools: Vec<ToolOrder> = LAUNCHERS
        .iter()
        .map(|name| {
            let real_index = dirs.iter().position(|dir| {
                let candidate = dir.join(name);
                dir.is_absolute()
                    && canonical(dir) != shim_canonical
                    && is_executable_file(&candidate)
                    && canonical(&candidate) != self_exe
            });
            ToolOrder {
                name: (*name).to_string(),
                shim_index,
                real_index,
                ahead: match (shim_index, real_index) {
                    (Some(shim), Some(real)) => shim < real,
                    (Some(_), None) => true,
                    _ => false,
                },
            }
        })
        .collect();
    let on_path = shim_index.is_some();
    let ahead_of_real_tools = on_path && tools.iter().all(|tool| tool.ahead);
    let counters = intercept_counters(host);
    InterceptStatus {
        installed,
        complete: installed
            && directory_exists
            && missing_shims.is_empty()
            && broken_shims.is_empty()
            && match_file_state == "current",
        path_line: path_line(&shim_dir),
        shim_dir,
        directory_exists,
        match_file,
        match_file_state,
        missing_shims,
        broken_shims,
        on_path,
        ahead_of_real_tools,
        tools,
        counters,
    }
}

pub(super) fn intercept_counters(host: &Path) -> BTreeMap<String, u64> {
    let mut counters = BTreeMap::new();
    for event in telemetry::read_events(host) {
        if event.command == "intercept" {
            *counters.entry(event.outcome).or_default() += 1;
        }
    }
    counters
}
