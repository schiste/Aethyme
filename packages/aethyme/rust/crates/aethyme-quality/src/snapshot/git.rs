//! What Git says about the repository.

use super::bytes_to_path;
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub(super) fn git_root(repo_path: &Path) -> Result<PathBuf, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .map_err(|error| format!("could not inspect repository: {error}"))?;
    if !output.status.success() {
        return Err("quality inspection requires a Git working tree".to_string());
    }
    let root = String::from_utf8(output.stdout)
        .map_err(|_| "repository root is not valid UTF-8".to_string())?;
    Ok(PathBuf::from(root.trim_end_matches(['\n', '\r'])))
}

/// Tracked paths the repository marks `linguist-generated` (set or `true`)
/// in `.gitattributes`: the conventional declaration that a file is
/// produced by a tool or a run rather than written by hand.
pub(super) fn linguist_generated_paths(
    root: &Path,
    nul_separated_paths: &[u8],
) -> Result<HashSet<PathBuf>, String> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["check-attr", "-z", "--stdin", "linguist-generated"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("could not read generated-file attributes: {error}"))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or("could not read generated-file attributes: no stdin")?;
    let input = nul_separated_paths.to_vec();
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let output = child
        .wait_with_output()
        .map_err(|error| format!("could not read generated-file attributes: {error}"))?;
    writer
        .join()
        .map_err(|_| "could not read generated-file attributes: writer panicked".to_string())?
        .map_err(|error| format!("could not read generated-file attributes: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "could not read generated-file attributes: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    // `-z` output is `<path> NUL <attribute> NUL <value> NUL` per path.
    let fields: Vec<&[u8]> = output.stdout.split(|byte| *byte == 0).collect();
    let mut generated = HashSet::new();
    for record in fields.as_chunks::<3>().0 {
        if matches!(record[2], b"set" | b"true") {
            generated.insert(bytes_to_path(record[0])?);
        }
    }
    Ok(generated)
}
