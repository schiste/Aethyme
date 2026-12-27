//! Whether a repository may be read in-process.

use super::*;

/// The config files' stamps when last read, and whether they switch off.
type ConfigSwitch = (Vec<FileStamp>, bool);

/// `[git] in_process = false` in the main checkout's `.aethyme/config.toml`
/// (or its YAML twin). Re-read whenever one of the files changes; an
/// unreadable or invalid file leaves every query to Git.
pub(super) fn configured_off(common_dir: &Path) -> bool {
    static SWITCHES: Mutex<Option<HashMap<PathBuf, ConfigSwitch>>> = Mutex::new(None);
    // A linked worktree names its common directory relatively (`../..`).
    let Ok(common_dir) = std::fs::canonicalize(common_dir) else {
        return true;
    };
    // Without a `<main checkout>/.git` common directory (a bare repository,
    // `--separate-git-dir`) the switch cannot be located, so Git answers.
    let Some(main) = common_dir
        .file_name()
        .filter(|name| *name == std::ffi::OsStr::new(".git"))
        .and_then(|_| common_dir.parent())
    else {
        return true;
    };
    let dir = main.join(aethyme_config::CONFIG_DIR);
    let Ok(stamps) = aethyme_config::candidate_file_names("config")
        .iter()
        .map(|name| FileStamp::of(&dir.join(name)))
        .collect::<Result<Vec<_>, _>>()
    else {
        return true;
    };
    let Ok(mut switches) = SWITCHES.lock() else {
        return true;
    };
    let switches = switches.get_or_insert_with(HashMap::new);
    if let Some((seen, off)) = switches.get(&dir)
        && *seen == stamps
    {
        return *off;
    }
    let off = match aethyme_config::load_config(&dir, "config") {
        Ok(None) => false,
        Ok(Some(document)) => in_process_off(&document.value),
        Err(_) => true,
    };
    switches.insert(dir, (stamps, off));
    off
}

/// A loose ref Git reads: an object id followed by nothing or whitespace, or
/// `ref:` with a target.
pub(super) fn well_formed_loose_ref(contents: &[u8]) -> bool {
    // gitoxide reads only `ref: <target>`; Git's other spellings fall back.
    if let Some(target) = contents.strip_prefix(b"ref: ") {
        return !target.trim_ascii().is_empty();
    }
    contents.len() >= 40
        && contents[..40].iter().all(u8::is_ascii_hexdigit)
        && contents[40..].first().is_none_or(u8::is_ascii_whitespace)
}

/// Whether the repository configuration names only extensions in
/// [`KNOWN_EXTENSIONS`]. Git reads extensions from this one file, without
/// includes; anything this parser does not follow leaves the query to Git.
pub(super) fn known_extensions_only(common_dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(common_dir.join("config")) else {
        return false;
    };
    let mut in_extensions = false;
    for line in text.lines() {
        let line = line.trim();
        if line.ends_with('\\') {
            return false;
        }
        if let Some(rest) = line.strip_prefix('[') {
            let Some((header, after)) = rest.split_once(']') else {
                return false;
            };
            let after = after.trim();
            if !after.is_empty() && !after.starts_with(['#', ';']) {
                return false;
            }
            let header = header.trim();
            in_extensions = header.eq_ignore_ascii_case("extensions");
            if !in_extensions && header.to_ascii_lowercase().starts_with("extensions") {
                return false;
            }
            continue;
        }
        if !in_extensions || line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        let key = line.split(['=', ' ', '\t']).next().unwrap_or_default();
        if !KNOWN_EXTENSIONS.contains(&key.to_ascii_lowercase().as_str()) {
            return false;
        }
    }
    true
}

pub(super) fn in_process_off(config: &toml::Value) -> bool {
    match config.get("git").map(|git| git.get("in_process")) {
        None | Some(None) => false,
        Some(Some(toml::Value::Boolean(on))) => !on,
        Some(Some(_)) => true,
    }
}

/// Run `query` in-process only, without the process-wide preconditions,
/// for the parity tests.
#[cfg(test)]
pub(super) fn in_process_only<T>(
    root: &Path,
    kind: ReadKind,
    query: impl FnOnce(&InProcess) -> Result<T, Fallback>,
) -> Result<T, Fallback> {
    in_process(root, kind, query)
}
