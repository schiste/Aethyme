//! The owner-only files of a project: the statements the human owns. The
//! adapter's sandbox denies writing them; the broker never writes them and
//! only digests them, so a change between sessions is reported.
//!
//! Flight (`FLIGHT.md`, ground rules): the owner authors `Props/` and
//! `pinned/Pinned/Challenge.lean`. Cert (`CERT.md` sections 3 and 4): the
//! approved statements are pinned before any proving, they are the cert
//! project's `statements.txt` and its trusted spec modules (`*Spec.lean`:
//! `<X>Spec`, `<Mod>MemSpec`, `<Mod>DomSpec`); the cert scaffold has no
//! `Props/` or `pinned/` of its own, so those names are owner-only there too.
//!
//! The digest (`owner_digest`) is `sha256` over `"<sha256 of file>  <path>\n"` lines, paths
//! relative to the workdir in byte order: the output of `shasum -a 256`
//! over the sorted file list, which `code-proof-common.sh` reproduces.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::lane::ProjectLane;

/// Files and directories the adapter's sandbox must deny writing, relative
/// to the workdir. Globbed trusted modules are not here: the sandbox takes
/// paths, so they are protected by a permission rule and by the digest.
pub fn denied_paths(lane: ProjectLane) -> Vec<String> {
    let state = lane.state_dir();
    let mut paths = vec![format!("{state}/pinned"), format!("{state}/Props")];
    if lane == ProjectLane::Cert {
        paths.push(format!("{state}/statements.txt"));
    }
    paths
}

fn is_spec_module(lane: ProjectLane, relative: &Path) -> bool {
    lane == ProjectLane::Cert
        && relative.starts_with(lane.state_dir())
        && !relative
            .components()
            .any(|part| part.as_os_str() == ".lake")
        && relative
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with("Spec.lean"))
}

/// The trusted spec modules that exist in `workdir`, absolute. The sandbox
/// takes paths, not globs, so each existing one is named explicitly; one the
/// agent creates later is caught by the digest, which covers additions.
pub fn existing_spec_modules(workdir: &Path, lane: ProjectLane) -> Vec<String> {
    let found = collect(workdir, lane).unwrap_or_default();
    found
        .keys()
        .filter(|relative| is_spec_module(lane, Path::new(relative)))
        .map(|relative| workdir.join(relative).display().to_string())
        .collect()
}

/// The relative path and content hash of every owner-only file in `workdir`.
/// A missing file or directory is simply absent.
pub fn collect(workdir: &Path, lane: ProjectLane) -> std::io::Result<BTreeMap<String, String>> {
    let _span = crate::phase_telemetry::span("proof_project_digest");
    let mut files: Vec<PathBuf> = Vec::new();
    let state = workdir.join(lane.state_dir());
    for relative in denied_paths(lane) {
        let path = workdir.join(&relative);
        if path.is_file() {
            files.push(path);
        } else if path.is_dir() {
            super::tree_walk::files_under(&path, &path, &|_| false, &mut files)?;
        }
    }
    if lane == ProjectLane::Cert && state.is_dir() {
        let mut candidates = Vec::new();
        let is_lake = |relative: &Path| relative.file_name().is_some_and(|name| name == ".lake");
        super::tree_walk::files_under(&state, &state, &is_lake, &mut candidates)?;
        files.extend(candidates.into_iter().filter(|path| {
            path.strip_prefix(workdir)
                .is_ok_and(|relative| is_spec_module(lane, relative))
        }));
    }
    let mut hashes = BTreeMap::new();
    for path in files {
        let relative = path
            .strip_prefix(workdir)
            .map_err(std::io::Error::other)?
            .to_string_lossy()
            .into_owned();
        if path.is_file() {
            hashes.insert(relative, super::owner_digest::hash_file(&path)?);
        }
    }
    Ok(hashes)
}
