//! The single writer: stage a generation, rename it, move `CURRENT`, prune.

use std::collections::HashSet;
use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::time::SystemTime;

use super::generations::{generation_name, generations, valid_generation_name};
use super::meta::io_error;
use super::{
    CURRENT_FILE, ImportMap, MAP_FILE, META_FILE, MainGraphError, MainGraphMeta, STALE_TMP,
};

fn sync_directory(path: &Path) -> Result<(), MainGraphError> {
    fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(io_error(path))
}

/// What [`publish_generation`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    pub generation: String,
    /// Older generations removed by this swap.
    pub pruned: usize,
    /// Size of the encoded map written.
    pub map_bytes: u64,
}

/// Write `map` and `meta` as a new generation and make it current.
///
/// The generation is written to `tmp-<pid>-<nanos>/`, fsynced, renamed to
/// `gen-<commit>-s<schema>`, and only then does `CURRENT` move, by renaming a
/// fully written `CURRENT.tmp-<pid>` over it. Then every generation except the
/// new one and the one it replaced is removed. A crash at any step leaves the
/// previous `CURRENT` serving.
pub fn publish_generation(
    root: &Path,
    meta: &MainGraphMeta,
    map: &ImportMap,
) -> Result<Published, MainGraphError> {
    fs::create_dir_all(root).map_err(io_error(root))?;
    let name = generation_name(&meta.commit);
    if !valid_generation_name(&name) {
        return Err(MainGraphError::Format(format!(
            "commit {:?} is not a 40-hex object id",
            meta.commit
        )));
    }
    let previous = fs::read_to_string(root.join(CURRENT_FILE))
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| valid_generation_name(text));

    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let staging = root.join(format!("tmp-{}-{nanos}", std::process::id()));
    fs::create_dir(&staging).map_err(io_error(&staging))?;
    let mut map_bytes = 0_u64;
    let write = (|| -> Result<(), MainGraphError> {
        let encoded = map.encode()?;
        map_bytes = encoded.len() as u64;
        let meta_bytes = serde_json::to_vec_pretty(meta)
            .map_err(|error| MainGraphError::Format(error.to_string()))?;
        for (file_name, bytes) in [(MAP_FILE, &encoded), (META_FILE, &meta_bytes)] {
            let path = staging.join(file_name);
            let mut file = fs::File::create(&path).map_err(io_error(&path))?;
            file.write_all(bytes).map_err(io_error(&path))?;
            file.sync_all().map_err(io_error(&path))?;
        }
        sync_directory(&staging)
    })();
    if let Err(error) = write {
        fs::remove_dir_all(&staging).ok();
        return Err(error);
    }

    // A rebuild of a commit that already has a generation gets a fresh
    // directory (a revision suffix) instead of replacing the old one, so a
    // reader holding the old directory is undisturbed and `CURRENT` below
    // always ends up naming the bytes just written.
    let mut name = name;
    let mut destination = root.join(&name);
    if destination.exists() {
        name = format!("{name}-r{nanos}");
        destination = root.join(&name);
    }
    fs::rename(&staging, &destination).map_err(io_error(&destination))?;
    sync_directory(root)?;

    let pointer = root.join(format!("{CURRENT_FILE}.tmp-{}", std::process::id()));
    {
        let mut file = fs::File::create(&pointer).map_err(io_error(&pointer))?;
        file.write_all(format!("{name}\n").as_bytes())
            .map_err(io_error(&pointer))?;
        file.sync_all().map_err(io_error(&pointer))?;
    }
    fs::rename(&pointer, root.join(CURRENT_FILE)).map_err(io_error(&pointer))?;
    sync_directory(root)?;

    let keep: HashSet<&str> = [Some(name.as_str()), previous.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    let mut pruned = 0;
    for (path, _) in generations(root) {
        let is_kept = path
            .file_name()
            .and_then(|file_name| file_name.to_str())
            .is_some_and(|file_name| keep.contains(file_name));
        if !is_kept && fs::remove_dir_all(&path).is_ok() {
            pruned += 1;
        }
    }
    remove_stale_staging(root);
    Ok(Published {
        generation: name,
        pruned,
        map_bytes,
    })
}

/// Remove staging directories of dead builders.
fn remove_stale_staging(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let stale = entry
            .metadata()
            .ok()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age > STALE_TMP);
        if stale && (name.starts_with("tmp-") || name.starts_with("CURRENT.tmp-")) {
            let path = entry.path();
            if path.is_dir() {
                fs::remove_dir_all(path).ok();
            } else {
                fs::remove_file(path).ok();
            }
        }
    }
}

/// Number of `gen-*` directories under `root`.
pub fn generation_count(root: &Path) -> usize {
    generations(root).len()
}
