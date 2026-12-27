//! The JSON response envelope.

use super::*;

/// A response packet whose label and exact request identity were checked
/// against one durable attempt before it can be imported.
#[derive(Debug, Clone)]
pub struct BoundResolutionResponse {
    pub(super) token: String,
    pub(super) session_label: String,
    pub(super) request: RecordRef,
    pub(super) input_manifest_sha256: String,
    pub(super) response: Response,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AttemptResponseEnvelope {
    pub(super) schema: String,
    pub(super) attempt_token: String,
    pub(super) session_label: String,
    pub(super) request_record_id: String,
    pub(super) request_object_sha256: String,
    pub(super) input_manifest_sha256: String,
    pub(super) response: AttemptResponseBody,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AttemptResponseBody {
    pub(super) kind: String,
    pub(super) detail: Option<String>,
    pub(super) brief: Option<String>,
    pub(super) writes: Option<Vec<AttemptResponseWrite>>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AttemptResponseWrite {
    pub(super) path: String,
    #[serde(default)]
    pub(super) delete: bool,
    pub(super) kind: Option<String>,
    pub(super) bytes_hex: Option<String>,
}

impl AttemptResponseBody {
    fn into_response(self) -> Result<Response, ResolutionError> {
        match self.kind.as_str() {
            "unresolved" => match (self.detail, self.brief, self.writes) {
                (Some(detail), None, None) => Ok(Response::Unresolved(detail)),
                _ => Err(invalid("unresolved response envelope fields")),
            },
            "inconclusive" => match (self.detail, self.brief, self.writes) {
                (Some(detail), None, None) => Ok(Response::Inconclusive(detail)),
                _ => Err(invalid("inconclusive response envelope fields")),
            },
            "proposal" => {
                let (None, brief, Some(writes)) = (self.detail, self.brief, self.writes) else {
                    return Err(invalid("proposal response envelope fields"));
                };
                if writes.len() > 4096 {
                    return Err(invalid("too many response paths"));
                }
                let mut proposal_writes = BTreeMap::new();
                for write in writes {
                    let file = if write.delete {
                        if write.kind.is_some() || write.bytes_hex.is_some() {
                            return Err(invalid("delete response path has file content"));
                        }
                        None
                    } else {
                        let kind = match write.kind.as_deref() {
                            Some("regular") => EntryKind::Regular,
                            Some("executable") => EntryKind::Executable,
                            Some("symlink") => EntryKind::Symlink,
                            _ => return Err(invalid("response file kind is missing or unknown")),
                        };
                        let bytes_hex = write
                            .bytes_hex
                            .as_deref()
                            .ok_or_else(|| invalid("response file bytes are missing"))?;
                        Some(ProposedFile {
                            kind,
                            bytes: decode_hex_bytes(bytes_hex)?,
                        })
                    };
                    if proposal_writes.insert(write.path, file).is_some() {
                        return Err(invalid("duplicate response path"));
                    }
                }
                Ok(Response::Proposal(Proposal {
                    writes: proposal_writes,
                    brief,
                }))
            }
            _ => Err(invalid("unknown response envelope kind")),
        }
    }
}

fn decode_hex_bytes(text: &str) -> Result<Vec<u8>, ResolutionError> {
    if !text.len().is_multiple_of(2)
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(invalid("response file bytes must be lowercase hexadecimal"));
    }
    let mut bytes = Vec::with_capacity(text.len() / 2);
    for index in (0..text.len()).step_by(2) {
        bytes.push(
            u8::from_str_radix(&text[index..index + 2], 16)
                .map_err(|_| invalid("response file bytes are malformed"))?,
        );
    }
    Ok(bytes)
}

/// Decode a versioned, strict JSON response envelope under the attempt's
/// persisted byte limit. The envelope binds the response to this exact token,
/// provenance label, archived request and input manifest.
pub fn decode_attempt_response_envelope(
    status: &ResolutionAttemptStatus,
    bytes: &[u8],
) -> Result<BoundResolutionResponse, ResolutionError> {
    if bytes.len() as u64 > status.limits.max_response_bytes {
        return Err(invalid(
            "response envelope exceeds its persisted byte limit",
        ));
    }
    let envelope: AttemptResponseEnvelope = serde_json::from_slice(bytes)
        .map_err(|error| invalid(format!("response envelope JSON: {error}")))?;
    if envelope.schema != ASYNC_RESPONSE_ENVELOPE_SCHEMA
        || envelope.attempt_token != status.token
        || envelope.session_label != status.session_label
        || envelope.request_record_id != status.request.id.as_str()
        || envelope.request_object_sha256 != status.request.object.hex()
        || envelope.input_manifest_sha256 != status.input_manifest_sha256
    {
        return Err(invalid("response envelope attempt binding mismatch"));
    }
    let response = envelope.response.into_response()?;
    encode_response(
        &response,
        usize::try_from(status.limits.max_response_bytes)
            .map_err(|_| invalid("stored response byte limit"))?,
    )?;
    Ok(BoundResolutionResponse {
        token: status.token.clone(),
        session_label: status.session_label.clone(),
        request: status.request.clone(),
        input_manifest_sha256: status.input_manifest_sha256.clone(),
        response,
    })
}
