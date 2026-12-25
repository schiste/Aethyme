//! Encoding a response.

use super::*;

/// Encode a response under an explicit caller limit. Used by offline tools
/// to create the canonical internal payload without provider or dispatch APIs.
pub fn encode_response_bytes(
    response: &Response,
    max_bytes: u64,
) -> Result<Vec<u8>, ResolutionError> {
    let max_bytes =
        usize::try_from(max_bytes).map_err(|_| invalid("asynchronous response byte limit"))?;
    encode_response(response, max_bytes)
}

pub(super) fn encode_response(
    response: &Response,
    max_bytes: usize,
) -> Result<Vec<u8>, ResolutionError> {
    if max_bytes == 0 || max_bytes > MAX_ASYNC_RESPONSE_BYTES {
        return Err(invalid("asynchronous response byte limit"));
    }
    let mut bytes = Vec::new();
    append_manifest_bytes(&mut bytes, ASYNC_RESPONSE_MAGIC, max_bytes)?;
    match response {
        Response::Unresolved(detail) => {
            append_manifest_bytes(&mut bytes, &[0], max_bytes)?;
            write_response_string(&mut bytes, detail, max_bytes)?;
        }
        Response::Inconclusive(detail) => {
            append_manifest_bytes(&mut bytes, &[1], max_bytes)?;
            write_response_string(&mut bytes, detail, max_bytes)?;
        }
        Response::Proposal(proposal) => {
            if proposal.writes.len() > 4096 {
                return Err(invalid("too many response paths"));
            }
            append_manifest_bytes(&mut bytes, &[2], max_bytes)?;
            match &proposal.brief {
                Some(brief) => {
                    append_manifest_bytes(&mut bytes, &[1], max_bytes)?;
                    write_response_string(&mut bytes, brief, max_bytes)?;
                }
                None => append_manifest_bytes(&mut bytes, &[0], max_bytes)?,
            }
            let count = u32::try_from(proposal.writes.len())
                .map_err(|_| invalid("too many response paths"))?;
            append_manifest_bytes(&mut bytes, &count.to_be_bytes(), max_bytes)?;
            for (path, file) in &proposal.writes {
                write_response_string(&mut bytes, path, max_bytes)?;
                match file {
                    None => append_manifest_bytes(&mut bytes, &[0], max_bytes)?,
                    Some(file) => {
                        append_manifest_bytes(&mut bytes, &[1], max_bytes)?;
                        append_manifest_bytes(
                            &mut bytes,
                            &[match file.kind {
                                EntryKind::Regular => 0,
                                EntryKind::Executable => 1,
                                EntryKind::Symlink => 2,
                            }],
                            max_bytes,
                        )?;
                        write_response_bytes(&mut bytes, &file.bytes, max_bytes)?;
                    }
                }
            }
        }
    }
    Ok(bytes)
}

fn write_response_string(
    bytes: &mut Vec<u8>,
    text: &str,
    max_bytes: usize,
) -> Result<(), ResolutionError> {
    write_response_bytes(bytes, text.as_bytes(), max_bytes)
}

fn write_response_bytes(
    bytes: &mut Vec<u8>,
    content: &[u8],
    max_bytes: usize,
) -> Result<(), ResolutionError> {
    let length =
        u64::try_from(content.len()).map_err(|_| invalid("response field is too large"))?;
    append_manifest_bytes(bytes, &length.to_be_bytes(), max_bytes)?;
    append_manifest_bytes(bytes, content, max_bytes)?;
    Ok(())
}
