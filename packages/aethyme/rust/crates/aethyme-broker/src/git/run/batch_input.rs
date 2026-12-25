//! The bounded standard input of batch queries.

use super::*;

/// Errors while staging a bounded `--stdin` list for Git.
#[derive(Debug)]
pub(in super::super) enum GitBatchInputError {
    TooLarge,
    TooManyQueries,
    TimedOut,
    Io(std::io::Error),
}

/// Check the complete input size before creating or writing the temporary file.
fn checked_git_batch_input_len(
    commits: &[String],
    deadline: Instant,
) -> Result<(), GitBatchInputError> {
    let mut total = 0_usize;
    for commit in commits {
        if Instant::now() >= deadline {
            return Err(GitBatchInputError::TimedOut);
        }
        let line_bytes = commit
            .len()
            .checked_add(1)
            .ok_or(GitBatchInputError::TooLarge)?;
        total = total
            .checked_add(line_bytes)
            .filter(|bytes| *bytes <= MAX_GIT_BATCH_INPUT_BYTES)
            .ok_or(GitBatchInputError::TooLarge)?;
    }
    if Instant::now() >= deadline {
        return Err(GitBatchInputError::TimedOut);
    }
    Ok(())
}

pub(super) const GIT_BATCH_INPUT_CHUNK_BYTES: usize = 8 * 1024;

pub(super) fn append_git_batch_bytes(
    file: &mut std::fs::File,
    buffer: &mut Vec<u8>,
    mut bytes: &[u8],
    deadline: Instant,
) -> Result<(), GitBatchInputError> {
    while !bytes.is_empty() {
        if Instant::now() >= deadline {
            return Err(GitBatchInputError::TimedOut);
        }
        let room = GIT_BATCH_INPUT_CHUNK_BYTES - buffer.len();
        let count = room.min(bytes.len());
        buffer.extend_from_slice(&bytes[..count]);
        bytes = &bytes[count..];
        if buffer.len() == GIT_BATCH_INPUT_CHUNK_BYTES {
            file.write_all(buffer).map_err(GitBatchInputError::Io)?;
            if Instant::now() >= deadline {
                return Err(GitBatchInputError::TimedOut);
            }
            buffer.clear();
        }
    }
    Ok(())
}

/// Stage commit names incrementally without allocating a second unbounded list.
pub(in super::super) fn git_batch_input(
    commits: &[String],
    deadline: Instant,
) -> Result<std::fs::File, GitBatchInputError> {
    checked_git_batch_input_len(commits, deadline)?;
    let mut file = tempfile::tempfile().map_err(GitBatchInputError::Io)?;
    if Instant::now() >= deadline {
        return Err(GitBatchInputError::TimedOut);
    }
    let mut buffer = Vec::with_capacity(GIT_BATCH_INPUT_CHUNK_BYTES);
    for commit in commits {
        if Instant::now() >= deadline {
            return Err(GitBatchInputError::TimedOut);
        }
        append_git_batch_bytes(&mut file, &mut buffer, commit.as_bytes(), deadline)?;
        append_git_batch_bytes(&mut file, &mut buffer, b"\n", deadline)?;
    }
    if Instant::now() >= deadline {
        return Err(GitBatchInputError::TimedOut);
    }
    if !buffer.is_empty() {
        file.write_all(&buffer).map_err(GitBatchInputError::Io)?;
        if Instant::now() >= deadline {
            return Err(GitBatchInputError::TimedOut);
        }
    }
    file.seek(SeekFrom::Start(0))
        .map_err(GitBatchInputError::Io)?;
    if Instant::now() >= deadline {
        return Err(GitBatchInputError::TimedOut);
    }
    Ok(file)
}
