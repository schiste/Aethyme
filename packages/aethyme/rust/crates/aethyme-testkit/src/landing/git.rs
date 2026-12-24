//! Plain Git in a fixture, free of any inherited Git environment.

use std::path::Path;
use std::process::Command;

fn git_command(cwd: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    // A test can run under a Git hook or a parent repository's environment;
    // none of it may leak into the fixture's commands.
    let inherited = std::env::vars_os()
        .map(|(key, _)| key)
        .filter(|key| key.to_string_lossy().starts_with("GIT_"))
        .collect::<Vec<_>>();
    for key in inherited {
        command.env_remove(key);
    }
    command
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(cwd);
    command
}

pub(super) fn try_git(cwd: &Path, args: &[&str]) -> Option<String> {
    let output = git_command(cwd, args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub(super) fn git(cwd: &Path, args: &[&str]) -> String {
    let output = git_command(cwd, args)
        .output()
        .unwrap_or_else(|error| panic!("spawn git {args:?}: {error}"));
    assert!(
        output.status.success(),
        "git {args:?} in {}: {}",
        cwd.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}
