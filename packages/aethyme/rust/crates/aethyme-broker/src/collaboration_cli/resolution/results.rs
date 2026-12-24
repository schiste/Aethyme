//! The packet, input, import and attachment of a resolution.

use super::*;

pub(in super::super) fn packet(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(rest, &["--attempt", "--session-label"], &[])?;
    let token = flags.one("--attempt")?;
    let label = flags.one("--session-label")?;
    let mut store = open(root)?;
    let status = resolution_api::attempt_status(&store, token, label).map_err(error)?;
    let (request, manifest) =
        resolution_api::exported_attempt_packet(&mut store, root, token, label).map_err(error)?;
    output(
        "aethyme.collab-resolution-packet/experimental-v0",
        json!({"status":status.to_json(),"packet":request.export_json(&status,&manifest).map_err(error)?}),
    )
}

pub(super) fn hex(bytes: &[u8]) -> Result<String, Failure> {
    let length = bytes
        .len()
        .checked_mul(2)
        .ok_or_else(|| Failure::usage("input encoding is too large"))?;
    let mut encoded = String::new();
    encoded
        .try_reserve_exact(length)
        .map_err(|_| Failure::domain("io", "cannot allocate input encoding".into()))?;
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    for byte in bytes {
        encoded.push(DIGITS[(byte >> 4) as usize] as char);
        encoded.push(DIGITS[(byte & 15) as usize] as char);
    }
    Ok(encoded)
}

pub(in super::super) fn input(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(
        rest,
        &["--attempt", "--session-label", "--snapshot", "--path"],
        &[],
    )?;
    let token = flags.one("--attempt")?;
    let label = flags.one("--session-label")?;
    let snapshot = SourceSnapshotId::parse(flags.one("--snapshot")?)
        .map_err(|error| Failure::usage(error.to_string()))?;
    let path = flags.one("--path")?;
    let mut store = open(root)?;
    let file = resolution_api::read_attempt_input(&mut store, root, token, label, &snapshot, path)
        .map_err(error)?;
    let file = match file {
        None => Value::Null,
        Some(file) => json!({
            "kind":match file.kind {
                EntryKind::Regular => "regular",
                EntryKind::Executable => "executable",
                EntryKind::Symlink => "symlink",
            },
            "bytes":file.bytes.len(),
            "sha256":ObjectDigest::of(&file.bytes).hex(),
            "bytes_hex":hex(&file.bytes)?,
        }),
    };
    output(
        "aethyme.collab-resolution-input/experimental-v0",
        json!({
            "attempt_token":token,"snapshot":snapshot.as_str(),"path":path,"file":file,
        }),
    )
}

pub(in super::super) fn import(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(rest, &["--attempt", "--session-label", "--proposal"], &[])?;
    let token = flags.one("--attempt")?;
    let label = flags.one("--session-label")?;
    let proposal = flags.one("--proposal")?;
    let mut store = open(root)?;
    let status = resolution_api::attempt_status(&store, token, label).map_err(error)?;
    let bytes = read_operator_bytes(proposal, status.limits.max_response_bytes)?;
    let bound = resolution_api::decode_attempt_response_envelope(&status, &bytes).map_err(error)?;
    let result = resolution_api::finish_bound_attempt(&mut store, root, &bound).map_err(error)?;
    let synthesized = matches!(
        &result.outcome,
        resolution_api::ResolutionOutcome::Synthesized(_)
    );
    let status = resolution_api::attempt_status(&store, token, label).map_err(error)?;
    output(
        "aethyme.collab-resolution-import/experimental-v0",
        json!({
            "status":status.to_json(),"outcome":result.outcome.code(),
            "requires_fresh_verification":synthesized,"attached_to_wave":false,
        }),
    )
}
