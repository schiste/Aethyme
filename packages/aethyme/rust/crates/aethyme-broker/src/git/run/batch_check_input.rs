//! The standard input of `cat-file --batch-check`.

use super::*;

/// Stage `cat-file --batch-check` requests without constructing the complete
/// query stream in memory. The count, bytes and deadline are checked before
/// Git is started so an oversized exact-tree scan cannot turn into an
/// unbounded write or wait.
pub(in super::super) fn git_batch_check_input(
    queries: &[(&str, &str)],
    deadline: Instant,
) -> Result<std::fs::File, GitBatchInputError> {
    if queries.len() > MAX_GIT_BATCH_QUERY_COUNT {
        return Err(GitBatchInputError::TooManyQueries);
    }

    checked_git_batch_check_input_len(queries, MAX_GIT_BATCH_INPUT_BYTES, deadline)?;

    let mut file = tempfile::tempfile().map_err(GitBatchInputError::Io)?;
    let mut buffer = Vec::with_capacity(GIT_BATCH_INPUT_CHUNK_BYTES);
    for (rev, path) in queries {
        append_git_batch_bytes(&mut file, &mut buffer, rev.as_bytes(), deadline)?;
        append_git_batch_bytes(&mut file, &mut buffer, b":", deadline)?;
        append_git_batch_bytes(&mut file, &mut buffer, path.as_bytes(), deadline)?;
        append_git_batch_bytes(&mut file, &mut buffer, b"\n", deadline)?;
    }
    if !buffer.is_empty() {
        file.write_all(&buffer).map_err(GitBatchInputError::Io)?;
    }
    if Instant::now() >= deadline {
        return Err(GitBatchInputError::TimedOut);
    }
    file.seek(SeekFrom::Start(0))
        .map_err(GitBatchInputError::Io)?;
    if Instant::now() >= deadline {
        return Err(GitBatchInputError::TimedOut);
    }
    Ok(file)
}

/// Check the complete query stream size before creating or writing the
/// temporary file. Each line includes the revision, path, separator and
/// newline, so long paths count against the same input bound.
pub(in super::super) fn checked_git_batch_check_input_len(
    queries: &[(&str, &str)],
    max_bytes: usize,
    deadline: Instant,
) -> Result<usize, GitBatchInputError> {
    let mut total = 0_usize;
    for (rev, path) in queries {
        if Instant::now() >= deadline {
            return Err(GitBatchInputError::TimedOut);
        }
        let line_bytes = rev
            .len()
            .checked_add(path.len())
            .and_then(|bytes| bytes.checked_add(2))
            .ok_or(GitBatchInputError::TooLarge)?;
        if line_bytes > max_bytes {
            return Err(GitBatchInputError::TooLarge);
        }
        total = total
            .checked_add(line_bytes)
            .filter(|bytes| *bytes <= max_bytes)
            .ok_or(GitBatchInputError::TooLarge)?;
    }
    Ok(total)
}

pub(in super::super) fn git_batch_input_error(
    args: &str,
    _started: Instant,
    _deadline: Instant,
    error: GitBatchInputError,
) -> GitError {
    match error {
        GitBatchInputError::TooLarge => GitError::Git {
            args: args.to_string(),
            stderr: format!("Git batch input exceeded {MAX_GIT_BATCH_INPUT_BYTES} bytes"),
        },
        GitBatchInputError::TooManyQueries => GitError::Git {
            args: args.to_string(),
            stderr: format!("Git batch exceeded {MAX_GIT_BATCH_QUERY_COUNT} queries"),
        },
        GitBatchInputError::TimedOut => {
            note_git_timeout();
            GitError::timed_out_before_start(args.to_string(), None, Duration::ZERO)
        }
        GitBatchInputError::Io(source) => GitError::Spawn {
            args: args.to_string(),
            source,
        },
    }
}
