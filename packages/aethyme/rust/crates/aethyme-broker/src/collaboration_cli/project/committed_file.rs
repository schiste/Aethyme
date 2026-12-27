//! Reading one committed regular file.

use super::*;

pub(in super::super) fn committed_regular_file(
    repo: &Path,
    commit: &CommitOid,
    snapshot: &SourceSnapshot,
    path: &str,
    limit: usize,
) -> Result<Vec<u8>, Failure> {
    let entry = snapshot
        .entries()
        .iter()
        .find(|entry| entry.path() == path.as_bytes())
        .ok_or_else(|| {
            Failure::refused(
                "committed_file_missing",
                format!("{path} is not present in committed HEAD"),
                CONFIRM_NEXT,
            )
        })?;
    if !matches!(entry.kind(), EntryKind::Regular | EntryKind::Executable) {
        return Err(Failure::refused(
            "symlinked_path",
            format!("committed {path} is not a regular file"),
            "commit the pointer and descriptor as regular files",
        ));
    }
    let spec = format!("{}:{path}", commit.as_str());
    let blob_output = archive::git(repo)
        .args(["rev-parse", "--verify", &spec])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| {
            Failure::domain(
                "git",
                format!("could not resolve committed {path}: {error}"),
            )
        })?;
    if !blob_output.status.success() {
        return Err(Failure::domain(
            "git",
            format!(
                "could not resolve committed {path}: {}",
                String::from_utf8_lossy(&blob_output.stderr).trim()
            ),
        ));
    }
    let blob_oid = String::from_utf8_lossy(&blob_output.stdout)
        .trim()
        .to_string();
    CommitOid::parse(&blob_oid)
        .map_err(|error| Failure::domain("git", format!("invalid committed blob id: {error}")))?;
    let size_output = archive::git(repo)
        .args(["cat-file", "-s", &blob_oid])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| {
            Failure::domain(
                "git",
                format!("could not inspect committed {path}: {error}"),
            )
        })?;
    if !size_output.status.success() {
        return Err(Failure::domain(
            "git",
            format!(
                "could not inspect committed {path}: {}",
                String::from_utf8_lossy(&size_output.stderr).trim()
            ),
        ));
    }
    let object_size = String::from_utf8_lossy(&size_output.stdout)
        .trim()
        .parse::<u64>()
        .map_err(|error| {
            Failure::domain("git", format!("invalid committed {path} size: {error}"))
        })?;
    if object_size > limit as u64 {
        return Err(Failure::refused(
            "file_too_large",
            format!("committed {path} exceeds the {limit}-byte bound"),
            "commit a smaller bounded file",
        ));
    }

    let mut child = archive::git(repo)
        .args(["cat-file", "blob", &blob_oid])
        .stdin(Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| {
            Failure::domain("git", format!("could not read committed {path}: {error}"))
        })?;
    let mut bytes = Vec::with_capacity(object_size as usize);
    let read = child
        .stdout
        .take()
        .ok_or_else(|| Failure::domain("git", "git cat-file did not expose stdout".into()))?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes);
    let output = child.wait_with_output().map_err(|error| {
        Failure::domain(
            "git",
            format!("could not finish reading committed {path}: {error}"),
        )
    })?;
    read.map_err(|error| {
        Failure::domain("git", format!("could not read committed {path}: {error}"))
    })?;
    if !output.status.success() {
        return Err(Failure::domain(
            "git",
            format!(
                "could not read committed {path}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        ));
    }
    if bytes.len() as u64 != object_size || bytes.len() > limit {
        return Err(Failure::refused(
            "file_too_large",
            format!("committed {path} did not match its bounded object size"),
            "commit a smaller bounded file",
        ));
    }
    if <[u8; 32]>::from(sha2::Sha256::digest(&bytes)) != *entry.content_sha256() {
        return Err(Failure::domain(
            "git",
            format!("committed {path} did not match the verified HEAD snapshot"),
        ));
    }
    Ok(bytes)
}
