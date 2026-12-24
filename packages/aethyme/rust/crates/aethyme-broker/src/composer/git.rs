//! Running Git against the repository.

use super::*;

pub(super) fn repo_git(
    repo: &Path,
    args: &[&str],
    file: Option<&Path>,
) -> Result<Vec<u8>, ComposeError> {
    let mut command = collaboration_archive::git(repo);
    command.args(args);
    if let Some(file) = file {
        command.arg(file);
    }
    run(&mut command, None)
}

/// A commit whose identity and date are fixed, so the same composition of
/// the same inputs is the same commit.
pub(super) fn repo_git_env(repo: &Path, args: &[&str]) -> Result<Vec<u8>, ComposeError> {
    let mut command = collaboration_archive::git(repo);
    command
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "i18n.commitEncoding=UTF-8",
        ])
        .args(args)
        .env("GIT_AUTHOR_NAME", "Aethyme composer")
        .env("GIT_AUTHOR_EMAIL", "composer@aethyme.invalid")
        .env("GIT_AUTHOR_DATE", "1970-01-01T00:00:00Z")
        .env("GIT_COMMITTER_NAME", "Aethyme composer")
        .env("GIT_COMMITTER_EMAIL", "composer@aethyme.invalid")
        .env("GIT_COMMITTER_DATE", "1970-01-01T00:00:00Z");
    run(&mut command, None)
}

pub(super) fn run(command: &mut Command, input: Option<&[u8]>) -> Result<Vec<u8>, ComposeError> {
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|source| io(Path::new("git"), source))?;
    if let Some(input) = input {
        let mut stdin = child.stdin.take().expect("piped");
        stdin
            .write_all(input)
            .map_err(|source| io(Path::new("git"), source))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|source| io(Path::new("git"), source))?;
    if !output.status.success() {
        return Err(ComposeError::Git(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }
    Ok(output.stdout)
}
