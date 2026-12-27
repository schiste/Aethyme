//! Git invocations and digests.

use super::*;

pub(super) fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(super) fn git_output(repo: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .map_err(|error| format!("run git {}: {error}", args.join(" ")))?;
    if !output.status.success() {
        return Err(format!("git {} failed", args.join(" ")));
    }
    String::from_utf8(output.stdout)
        .map(|value| value.trim().to_string())
        .map_err(|_| format!("git {} returned non-UTF-8 output", args.join(" ")))
}

pub(super) fn run_git(repo: &Path, args: &[&str]) -> Result<(), String> {
    git_output(repo, args).map(|_| ())
}

pub(super) fn run_git_external(
    source: &Path,
    args: &[&str],
    destination: Option<&Path>,
) -> Result<(), String> {
    let mut command = Command::new("git");
    command.args(args).arg(source);
    if let Some(destination) = destination {
        command.arg(destination);
    }
    let status = command
        .status()
        .map_err(|error| format!("materialize enrollment base: {error}"))?;
    if !status.success() {
        return Err("materialize enrollment base failed".into());
    }
    Ok(())
}
