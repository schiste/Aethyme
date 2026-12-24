//! Merging one file, and naming the engine that did.

use super::*;

/// A clean three-way line merge of `current` and `result` from `base`, or
/// `None` on any conflict.
pub(super) fn merge_file(
    scratch: &Path,
    base: &[u8],
    current: &[u8],
    result: &[u8],
    bounded: bool,
) -> Result<Option<Vec<u8>>, ComposeError> {
    let write = |name: &str, bytes: &[u8]| -> Result<PathBuf, ComposeError> {
        let path = scratch.join(name);
        std::fs::write(&path, bytes).map_err(|source| io(&path, source))?;
        Ok(path)
    };
    let current = write("current", current)?;
    let base = write("base", base)?;
    let result = write("result", result)?;
    let mut command = engine(scratch);
    command
        .args([
            "merge-file",
            "-p",
            "-L",
            "current",
            "-L",
            "base",
            "-L",
            "result",
        ])
        .arg(&current)
        .arg(&base)
        .arg(&result)
        .stdin(Stdio::null());
    let output = if bounded {
        match crate::bounded_output::output_limited(
            &mut command,
            std::time::Duration::from_secs(5),
            8 * 1024 * 1024,
        )
        .map_err(|source| io(Path::new("git"), source))?
        {
            crate::bounded_output::LimitedOutput::Completed(output) => output,
            crate::bounded_output::LimitedOutput::Deadline => {
                return Err(ComposeError::EngineBudget(
                    "text fallback deadline exhausted".into(),
                ));
            }
            crate::bounded_output::LimitedOutput::OutputLimit => {
                return Err(ComposeError::EngineBudget(
                    "text fallback output limit exhausted".into(),
                ));
            }
        }
    } else {
        command
            .output()
            .map_err(|source| io(Path::new("git"), source))?
    };
    match output.status.code() {
        Some(0) => Ok(Some(output.stdout)),
        Some(code) if (1..=127).contains(&code) => Ok(None),
        _ => Err(ComposeError::Git(format!(
            "merge-file failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))),
    }
}

/// `git` run in `dir`, outside any repository (discovery stops at `dir`'s
/// parent), with no system or global configuration, so neither a
/// configured conflict style nor a repository's own configuration can
/// change what the profile does.
fn engine(dir: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(dir)
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap_or(dir))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE");
    command
}

pub(super) fn git_version() -> Result<String, ComposeError> {
    let output = engine(&std::env::temp_dir())
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .map_err(|source| io(Path::new("git"), source))?;
    if !output.status.success() {
        return Err(ComposeError::Git("git --version failed".into()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}
