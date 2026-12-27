//! Sending requests to a running service.

use super::*;

/// No fallback or automatic service startup: failure remains visible to callers.
pub fn ping(directory: &Path) -> io::Result<Response> {
    let mut stream = connect(directory)?;
    let request = Request::ping(1);
    write_message(&mut stream, &request)?;
    let response: Response = read_message(&mut stream)?;
    response.validate_for(&request)?;
    Ok(response)
}

/// Submit exactly once. A lost reply can be reconciled with Lookup using the
/// same durable request key; the client never starts work through a fallback.
pub fn job_request(
    directory: &Path,
    method: job_protocol::Method,
) -> io::Result<job_protocol::Response> {
    send_job_request(directory, method, None)
}

/// Pin every request to a previously verified repository identity. An older
/// server may refuse the new field; this client never downgrades or falls back.
pub fn scoped_job_request(
    directory: &Path,
    repository_key: &str,
    method: job_protocol::Method,
) -> io::Result<job_protocol::Response> {
    if repository_key.len() != 64
        || !repository_key
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid repository identity key",
        ));
    }
    send_job_request(directory, method, Some(repository_key.to_owned()))
}

fn send_job_request(
    directory: &Path,
    method: job_protocol::Method,
    repository_key: Option<String>,
) -> io::Result<job_protocol::Response> {
    let mut stream = connect(directory)?;
    let request = job_protocol::Request {
        protocol_version: job_protocol::VERSION,
        request_id: 1,
        repository_key,
        method,
    };
    write_message(&mut stream, &request)?;
    let response: job_protocol::Response = read_message(&mut stream)?;
    if response.protocol_version != request.protocol_version
        || response.request_id != request.request_id
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "job response version or correlation differs",
        ));
    }
    Ok(response)
}
