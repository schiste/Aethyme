//! Bounded Git queries about the source checkout.

use super::*;

fn git_command(manifest_dir: &Path, args: &[&str]) -> Option<Output> {
    let mut command = Command::new("git");
    source_git_environment(&mut command);
    command.current_dir(manifest_dir).args(args);
    let output = command.output().ok()?;
    output.status.success().then_some(output)
}

pub(super) fn git_output(manifest_dir: &Path, args: &[&str]) -> Option<String> {
    let output = git_command(manifest_dir, args)?;
    let text = String::from_utf8(output.stdout).ok()?;
    let trimmed = text.trim_end_matches(['\r', '\n']);
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub(super) fn git_stdout_bounded(
    manifest_dir: &Path,
    args: &[&str],
    limit: usize,
) -> Option<Vec<u8>> {
    let mut command = Command::new("git");
    source_git_environment(&mut command);
    command
        .current_dir(manifest_dir)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let mut bytes = Vec::new();
    if stdout
        .by_ref()
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .is_err()
    {
        let _kill_result = child.kill();
        let _wait_result = child.wait();
        return None;
    }
    if bytes.len() > limit {
        let _kill_result = child.kill();
        let _wait_result = child.wait();
        return None;
    }
    child.wait().ok()?.success().then_some(bytes)
}

pub(super) fn git_exit_code(manifest_dir: &Path, args: &[&str], index_file: &Path) -> Option<i32> {
    let mut command = Command::new("git");
    source_git_environment(&mut command);
    let attributes_file = format!("core.attributesFile={}", null_device());
    command
        .env("GIT_INDEX_FILE", index_file)
        .current_dir(manifest_dir)
        .arg("--attr-source=HEAD")
        .args(["-c", attributes_file.as_str(), "-c", "core.fsmonitor=false"])
        .args(["-c", "core.untrackedCache=false"])
        .args(args);
    command.output().ok()?.status.code()
}
