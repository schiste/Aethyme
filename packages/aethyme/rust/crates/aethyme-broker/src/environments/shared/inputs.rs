//! Revisions and input digests of the main checkout.

use crate::environments::ENVIRONMENTS_FILE;
use crate::environments::lifecycle::LifecycleError;
use sha2::{Digest, Sha256};
use std::path::Path;

pub(super) fn io(error: impl std::fmt::Display) -> LifecycleError {
    LifecycleError::Io(error.to_string())
}

pub(super) fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = crate::git::git_command()
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|error| format!("git {}: {error}", args.join(" ")))?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// The digest a `redeploy_on = "inputs"` entry redeploys on (#1297): every
/// file at `commit` matching `inputs`, plus the environments file itself (so
/// a change to the profile or the entry always redeploys), by path, mode and
/// blob id. Read from the commit's tree, so nothing is exported to decide.
pub fn inputs_digest(main_root: &Path, commit: &str, inputs: &[String]) -> Result<String, String> {
    let mut builder = globset::GlobSetBuilder::new();
    for pattern in inputs {
        builder.add(
            globset::GlobBuilder::new(pattern)
                .literal_separator(true)
                .build()
                .map_err(|e| format!("{pattern:?}: {e}"))?,
        );
    }
    let set = builder.build().map_err(|e| e.to_string())?;
    let listing = git(main_root, &["ls-tree", "-r", "--full-tree", commit])?;
    let mut digest = Sha256::new();
    for line in listing.lines() {
        let Some((meta, path)) = line.split_once('\t') else {
            continue;
        };
        if path == ENVIRONMENTS_FILE || set.is_match(path) {
            digest.update(meta.as_bytes());
            digest.update(b"\t");
            digest.update(path.as_bytes());
            digest.update(b"\n");
        }
    }
    Ok(format!("{:x}", digest.finalize()))
}

/// The commit a shared environment's `ref` names right now. Local refs only:
/// fetching stays with the commands that already fetch.
pub fn resolve_ref(main_root: &Path, reference: &str) -> Result<String, String> {
    let candidates: Vec<&str> = match reference {
        "default_branch" => vec![
            "origin/HEAD",
            "origin/main",
            "origin/master",
            "main",
            "master",
        ],
        "integration" => vec!["aethyme/integration"],
        other => vec![other],
    };
    for candidate in &candidates {
        if let Ok(sha) = git(
            main_root,
            &["rev-parse", "--verify", &format!("{candidate}^{{commit}}")],
        ) {
            return Ok(sha);
        }
    }
    Err(format!(
        "ref {reference:?} does not resolve (tried {})",
        candidates.join(", ")
    ))
}
