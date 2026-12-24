use super::*;

#[derive(Debug, Clone, Serialize)]
pub struct InstallReport {
    pub shim_dir: PathBuf,
    pub target: PathBuf,
    pub match_file: PathBuf,
    pub shims: Vec<String>,
    pub created: Vec<String>,
    pub removed: Vec<String>,
    pub managed_entries: usize,
    pub path_line: String,
    pub phases_ms: BTreeMap<&'static str, u64>,
}

pub(super) fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

pub(super) fn ensure_private_directory(directory: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)
}

/// The line the owner adds so agent hosts find the shims first.
pub fn path_line(shim_dir: &Path) -> String {
    let escaped: String = shim_dir
        .to_string_lossy()
        .chars()
        .flat_map(|c| match c {
            '"' | '$' | '`' | '\\' => vec!['\\', c],
            other => vec![other],
        })
        .collect();
    format!("export PATH=\"{escaped}:$PATH\"")
}

/// Create or refresh the shims and the match file.
pub fn install(
    host: &Path,
    dir: Option<&Path>,
    set: &MatchSet,
    target: &Path,
) -> Result<InstallReport, String> {
    let started = Instant::now();
    let mut phases = BTreeMap::new();
    let shim_dir = match dir {
        Some(dir) if !dir.is_absolute() => {
            return Err(format!("--dir {} must be absolute", dir.display()));
        }
        Some(dir) => dir.to_path_buf(),
        None => default_shim_dir(host),
    };
    let phase = Instant::now();
    prepare_shim_dir(&shim_dir)?;
    let names = shim_names(set);
    let (created, removed) = sync_shims(&shim_dir, &names, target)?;
    phases.insert("shims", elapsed_ms(phase));
    let phase = Instant::now();
    let text = render_match_file(set, &shim_dir)?;
    write_private(host, &match_file_path(host), text.as_bytes())
        .map_err(|error| format!("cannot write the match file: {error}"))?;
    phases.insert("match_file", elapsed_ms(phase));
    phases.insert("total", elapsed_ms(started));
    Ok(InstallReport {
        path_line: path_line(&shim_dir),
        shim_dir,
        target: target.to_path_buf(),
        match_file: match_file_path(host),
        shims: names,
        created,
        removed,
        managed_entries: set.entries.len(),
        phases_ms: phases,
    })
}
