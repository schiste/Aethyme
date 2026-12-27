//! Validating job status and reading results.

use super::*;

pub(super) fn validate_status(
    job: &Status,
    job_id: i64,
    operation: &JobOperation,
    deadline_ms: i64,
) -> io::Result<()> {
    if job_id <= 0
        || job.id != job_id
        || &job.operation != operation
        || job.deadline_ms != deadline_ms
    {
        return Err(invalid("shared job identity or inputs differ"));
    }
    Ok(())
}

/// Shared by the legacy manual result command and the repository-pinned client.
pub(crate) fn read_result(
    mut request: impl FnMut(Method) -> io::Result<Reply>,
    job_id: i64,
) -> io::Result<serde_json::Value> {
    let mut encoded = String::new();
    loop {
        let Reply::ResultChunk {
            job_id: returned_id,
            offset,
            next_offset,
            complete,
            data,
        } = request(Method::ResultChunk {
            job_id,
            offset: encoded.len(),
        })?
        else {
            return Err(invalid("unexpected result reply"));
        };
        if returned_id != job_id
            || offset != encoded.len()
            || next_offset != offset.saturating_add(data.len())
            || data.len() > wire::RESULT_CHUNK_BYTES
            || next_offset > 1024 * 1024
            || (!complete && data.is_empty())
        {
            return Err(invalid("invalid result chunk"));
        }
        encoded.push_str(&data);
        if complete {
            return serde_json::from_str(&encoded).map_err(invalid);
        }
    }
}
