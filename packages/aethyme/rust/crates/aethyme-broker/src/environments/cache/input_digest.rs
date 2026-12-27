//! Digesting a build's input files.

use crate::environments::compile::CompiledComponent;
use globset::{GlobBuilder, GlobSetBuilder};
use sha2::{Digest, Sha256};
use std::path::Path;

/// Files under `worktree` matching `patterns`: tracked plus untracked files
/// Git does not ignore, sorted.
fn matching_files(worktree: &Path, patterns: &[String]) -> Result<Vec<String>, String> {
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        builder.add(
            GlobBuilder::new(pattern)
                .literal_separator(true)
                .build()
                .map_err(|e| format!("{pattern:?}: {e}"))?,
        );
    }
    let set = builder.build().map_err(|e| e.to_string())?;
    let output = crate::git::git_command()
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .current_dir(worktree)
        .output()
        .map_err(|e| format!("git ls-files: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "git ls-files: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let mut files: Vec<String> = output
        .stdout
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .filter(|p| set.is_match(p.as_str()))
        .collect();
    files.sort();
    files.dedup();
    Ok(files)
}

/// What one input path contributes: a file's content, a symlink's target, or
/// what kind of thing it is. A tracked file deleted from the working tree is
/// an input change, not an error.
fn path_fingerprint(path: &Path) -> Result<Vec<u8>, String> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(b"deleted".to_vec());
        }
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    if metadata.file_type().is_symlink() {
        let target = std::fs::read_link(path).map_err(|e| format!("{}: {e}", path.display()))?;
        return Ok(format!("link:{}", target.display()).into_bytes());
    }
    if metadata.is_dir() {
        // A submodule gitlink or a directory matched by name.
        return Ok(b"directory".to_vec());
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Sha256::digest(&bytes).to_vec())
}

/// The content digest of one cacheable step.
pub fn input_digest(
    worktree: &Path,
    kind: &str,
    component: &CompiledComponent,
    command: &str,
    patterns: &[String],
) -> Result<String, String> {
    let mut digest = Sha256::new();
    let mut part = |bytes: &[u8]| {
        digest.update((bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
    };
    for text in [
        "aethyme-env-cache/v2",
        kind,
        &component.name,
        command,
        std::env::consts::OS,
        std::env::consts::ARCH,
    ] {
        part(text.as_bytes());
    }
    for path in matching_files(worktree, patterns)? {
        part(path.as_bytes());
        part(&path_fingerprint(&worktree.join(&path))?);
    }
    for (name, value) in &component.env {
        part(format!("env:{name}={value}").as_bytes());
    }
    let mut passed: Vec<&String> = component
        .pass_env
        .iter()
        .chain(&component.cache_env)
        .collect();
    passed.sort();
    passed.dedup();
    for name in passed {
        let value = std::env::var(name).unwrap_or_default();
        part(format!("host:{name}={value}").as_bytes());
    }
    Ok(format!("{:x}", digest.finalize()))
}
