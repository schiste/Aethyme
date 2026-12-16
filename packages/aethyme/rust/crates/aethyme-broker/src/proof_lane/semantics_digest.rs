//! The digest of the flight semantics' `.lake` build outputs, which the
//! broker computes itself before and after every session (`semantics_check`).
//!
//! Every entry under `<semantics>/.lake` is a line, in byte order of its path
//! relative to `<semantics>`: `"<marker> <hash>  <path>\n"`, where a regular
//! file is `f` and the sha256 of its content, a symbolic link is `l` and the
//! sha256 of its target string (never followed), and a directory is `d -`.
//! Any other kind of entry (socket, pipe, device) is an error, so it is never
//! trusted. The digest is the sha256 of the listing; an absent `.lake` is the
//! empty listing. `code-proof-common.sh` (`cp_tree_digest`) reproduces it.

use std::collections::BTreeMap;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use sha2::{Digest, Sha256};

fn hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, String>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let relative = path
            .strip_prefix(base)
            .map_err(std::io::Error::other)?
            .to_string_lossy()
            .into_owned();
        let kind = entry.file_type()?;
        let line = if kind.is_symlink() {
            format!(
                "l {}",
                hex(std::fs::read_link(&path)?.as_os_str().as_bytes())
            )
        } else if kind.is_dir() {
            walk(base, &path, out)?;
            "d -".to_string()
        } else if kind.is_file() {
            let mut hasher = Sha256::new();
            std::io::copy(&mut std::fs::File::open(&path)?, &mut hasher)?;
            format!("f {:x}", hasher.finalize())
        } else {
            return Err(std::io::Error::other(format!(
                "unsupported entry under .lake: {relative}"
            )));
        };
        out.insert(relative, line);
    }
    Ok(())
}

/// The digest of `semantics/.lake` (see the module documentation).
pub(super) fn digest(semantics: &Path) -> std::io::Result<String> {
    let _span = crate::phase_telemetry::span("proof_semantics_digest");
    let lake = semantics.join(".lake");
    let mut entries = BTreeMap::new();
    match std::fs::symlink_metadata(&lake) {
        Ok(meta) if meta.is_dir() => walk(semantics, &lake, &mut entries)?,
        Ok(_) => return Err(std::io::Error::other(".lake is not a directory")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listing: String = entries
        .iter()
        .map(|(path, line)| format!("{line}  {path}\n"))
        .collect();
    Ok(hex(listing.as_bytes()))
}
