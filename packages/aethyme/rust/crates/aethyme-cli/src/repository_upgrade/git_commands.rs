//! Git invocations and digests.

use super::*;

pub(super) fn git_root(repo_hint: &Path) -> Result<PathBuf, String> {
    let root = git(repo_hint, &["rev-parse", "--show-toplevel"])?;
    Ok(PathBuf::from(root))
}

pub(super) fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let output = git_bytes(repo, args)?;
    Ok(String::from_utf8_lossy(&output).trim().to_string())
}

pub(super) fn git_bytes(repo: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .map_err(|error| format!("run git {}: {error}", args.join(" ")))?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

pub(super) fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
