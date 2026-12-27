//! Capturing the effective configuration within bounds.

use super::*;

/// Bound the effective config copied into a one-shot exact-endpoint query.
/// It is captured from the real checkout, but replayed in an isolated Gitdir
/// after URL rewrite rules and include directives have been removed.
pub(in super::super) const MAX_PUSH_QUERY_CONFIG_BYTES: usize = 64 * 1024;

pub(in super::super) const MAX_PUSH_QUERY_CONFIG_ENTRIES: usize = 256;

#[derive(Debug, Clone)]
pub(in super::super) struct GitConfigEntry {
    pub(in super::super) key: String,
    pub(in super::super) value: String,
}

/// Capture the effective config once, with a strict memory and entry bound.
/// `--includes` expands conditional includes in the source checkout; replay
/// later drops the include directives themselves so they cannot be resolved
/// again against the temporary Gitdir.
pub(in super::super) fn capture_bounded_git_config(
    root: &Path,
) -> Result<Vec<GitConfigEntry>, GitError> {
    const DISPLAY_ARGS: &str = "config --null --list --includes";
    let mut command = git_command();
    command
        .args(["config", "--null", "--list", "--includes"])
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0");
    let started = Instant::now();
    let output = match crate::bounded_output::output_limited(
        &mut command,
        git_timeout(),
        MAX_PUSH_QUERY_CONFIG_BYTES,
    )
    .map_err(|source| GitError::Spawn {
        args: DISPLAY_ARGS.into(),
        source,
    })? {
        crate::bounded_output::LimitedOutput::Completed(output) => output,
        crate::bounded_output::LimitedOutput::Deadline => {
            return Err(GitError::timed_out_running(
                DISPLAY_ARGS,
                Some(root),
                started,
                outer_deadline_bounds(started, git_timeout()),
                git_timeout(),
            ));
        }
        crate::bounded_output::LimitedOutput::OutputLimit => {
            return Err(GitError::Git {
                args: DISPLAY_ARGS.into(),
                stderr: "effective Git configuration exceeded its bounded capture limit".into(),
            });
        }
    };
    if !output.status.success() {
        return Err(GitError::Git {
            args: DISPLAY_ARGS.into(),
            stderr: "effective Git configuration could not be captured".into(),
        });
    }

    parse_bounded_git_config(&output.stdout)
}

pub(in super::super) fn parse_bounded_git_config(
    bytes: &[u8],
) -> Result<Vec<GitConfigEntry>, GitError> {
    const DISPLAY_ARGS: &str = "config --null --list --includes";
    if bytes.len() > MAX_PUSH_QUERY_CONFIG_BYTES {
        return Err(GitError::Git {
            args: DISPLAY_ARGS.into(),
            stderr: "effective Git configuration exceeded its bounded capture limit".into(),
        });
    }
    if !bytes.is_empty() && bytes.last() != Some(&0) {
        return Err(GitError::Git {
            args: DISPLAY_ARGS.into(),
            stderr: "effective Git configuration was truncated".into(),
        });
    }
    let mut entries = Vec::new();
    if bytes.is_empty() {
        return Ok(entries);
    }
    for record in bytes[..bytes.len() - 1].split(|byte| *byte == 0) {
        if entries.len() >= MAX_PUSH_QUERY_CONFIG_ENTRIES {
            return Err(GitError::Git {
                args: DISPLAY_ARGS.into(),
                stderr: "effective Git configuration exceeded its bounded entry limit".into(),
            });
        }
        let Some(separator) = record.iter().position(|byte| *byte == b'\n') else {
            return Err(GitError::Git {
                args: DISPLAY_ARGS.into(),
                stderr: "effective Git configuration contained a valueless or malformed entry"
                    .into(),
            });
        };
        let key = std::str::from_utf8(&record[..separator]).map_err(|_| GitError::Git {
            args: DISPLAY_ARGS.into(),
            stderr: "effective Git configuration contained a non-UTF-8 key".into(),
        })?;
        let value = std::str::from_utf8(&record[separator + 1..]).map_err(|_| GitError::Git {
            args: DISPLAY_ARGS.into(),
            stderr: "effective Git configuration contained a non-UTF-8 value".into(),
        })?;
        if key.is_empty() {
            return Err(GitError::Git {
                args: DISPLAY_ARGS.into(),
                stderr: "effective Git configuration contained an empty key".into(),
            });
        }
        entries.push(GitConfigEntry {
            key: key.into(),
            value: value.into(),
        });
    }
    Ok(entries)
}
