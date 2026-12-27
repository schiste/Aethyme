//! Exporting, and reading the operator document.

use super::*;

pub(in super::super) fn export(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(
        rest,
        &[
            "--target",
            "--issuer",
            "--source",
            "--record",
            "--audience",
            "--output",
        ],
        &["--source", "--record"],
    )?;
    let name = flags.one("--target")?;
    let issuer = flags.one("--issuer")?;
    let audience = flags.one("--audience")?;
    let output = flags.one("--output")?;
    let sources = flags
        .many("--source")
        .iter()
        .map(|s| SourceSnapshotId::parse(s).map_err(|e| Failure::usage(e.to_string())))
        .collect::<Result<Vec<_>, _>>()?;
    let records = flags
        .many("--record")
        .iter()
        .map(|s| {
            let (id, digest) = s
                .split_once('@')
                .ok_or_else(|| Failure::usage("--record requires ID@SHA256"))?;
            let id = parse_record(id)?;
            let digest = parse_record(digest)?;
            Ok(restore::RecordRef {
                id,
                object: crate::collaboration_archive::ObjectDigest::from_bytes(
                    (0..32)
                        .map(|i| {
                            u8::from_str_radix(&digest.as_str()[7 + i * 2..9 + i * 2], 16)
                                .expect("validated canonical digest")
                        })
                        .collect::<Vec<_>>()
                        .try_into()
                        .expect("32 digest bytes"),
                ),
            })
        })
        .collect::<Result<Vec<_>, Failure>>()?;
    if sources.is_empty() || sources.len() > 64 || records.len() > 128 {
        return Err(Failure::usage(
            "export needs 1..64 sources and at most 128 records",
        ));
    }
    let mut store = open(root)?;
    let owner = existing_owner(&mut store, name, issuer)?;
    let scope = restore::Scope {
        origin: store.project().as_str().into(),
        visibility: "local_project".into(),
        audience: audience.into(),
    };
    let (byte_count, bundle_digest) = restore::export_to_path(
        &mut store,
        &owner,
        &scope,
        &restore::Selection { sources, records },
        Path::new(output),
    )
    .map_err(|e| {
        let code = match &e {
            restore::RestoreError::Invalid(_) => "invalid_export",
            restore::RestoreError::Unsupported(_) => "unsupported_profile",
            restore::RestoreError::Missing(_) => "export_missing",
            restore::RestoreError::Binding => "export_binding",
            restore::RestoreError::Unknown => "export_unknown",
            restore::RestoreError::Io(_) => "io",
            restore::RestoreError::Sqlite(_) => "sqlite",
            _ => "failed",
        };
        Failure::domain(code, e.to_string())
    })?;
    Ok((
        json!({"schema":"aethyme.collab-export/experimental-v0","profile":restore::PROFILE,"bundle":bundle_digest.hex(),"bytes":byte_count,"historical_only":true,"grants_authority":false,"source_released":false,"publication_guard_held_through_sync":true}),
        "Historical source bundle written exclusively; source remains retained\n".into(),
    ))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ResourceAppointment {
    pub(super) host_state: std::path::PathBuf,
    pub(super) temporary_root: std::path::PathBuf,
    pub(super) meter_image: String,
    pub(super) memory_mib: u32,
    pub(super) disk_mib: u32,
    pub(super) process_slots: u32,
    pub(super) job_slots: u32,
    pub(super) host_floor_bytes: u64,
    pub(super) daemon_floor_bytes: u64,
}

pub(super) fn read_operator<T: serde::de::DeserializeOwned>(path: &str) -> Result<T, Failure> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(io)?;
    let metadata = file.metadata().map_err(io)?;
    if !metadata.is_file() || metadata.len() > MAX_SPEC {
        return Err(Failure::usage(
            "bounded regular operator specification required",
        ));
    }
    let mut bytes = vec![];
    file.take(MAX_SPEC + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() as u64 > MAX_SPEC {
        return Err(Failure::usage("operator specification too large"));
    }
    serde_json::from_slice(&bytes).map_err(|e| Failure::usage(e.to_string()))
}

pub(in super::super) fn read_operator_bytes(
    path: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, Failure> {
    use std::io::Read;
    let read_limit = max_bytes
        .checked_add(1)
        .ok_or_else(|| Failure::usage("operator file byte limit is too large"))?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(io)?;
    let metadata = file.metadata().map_err(io)?;
    if !metadata.is_file() || metadata.len() > max_bytes {
        return Err(Failure::usage("bounded regular operator file required"));
    }
    let capacity = usize::try_from(metadata.len())
        .map_err(|_| Failure::usage("operator file does not fit in memory"))?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(capacity)
        .map_err(|_| Failure::usage("operator file allocation exceeds available memory"))?;
    file.take(read_limit).read_to_end(&mut bytes).map_err(io)?;
    if bytes.len() as u64 > max_bytes {
        return Err(Failure::usage("operator file too large"));
    }
    Ok(bytes)
}
