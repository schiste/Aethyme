//! The local Git exclude update.

use super::*;

pub(super) fn local_exclude_state(
    repo: &aethyme_broker::GitRepo,
) -> Result<(String, String, bool), String> {
    let path = repo
        .git_common_dir()
        .map_err(|error| error.to_string())?
        .join("info/exclude");
    let before = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(format!("inspect local Git exclude: {error}")),
    };
    let after = local_exclude_after(&before);
    Ok((sha256(&before), sha256(&after), before != after))
}

fn local_exclude_after(before: &[u8]) -> Vec<u8> {
    if before
        .windows(RUNTIME_EXCLUDE_BLOCK.len())
        .any(|window| window == RUNTIME_EXCLUDE_BLOCK.as_bytes())
    {
        return before.to_vec();
    }
    let mut after = before.to_vec();
    if !after.is_empty() && !after.ends_with(b"\n") {
        after.push(b'\n');
    }
    if !after.is_empty() && !after.ends_with(b"\n\n") {
        after.push(b'\n');
    }
    after.extend_from_slice(RUNTIME_EXCLUDE_BLOCK.as_bytes());
    after
}

pub(super) fn ensure_local_runtime_exclude(
    repo: &aethyme_broker::GitRepo,
    journal: &EnrollmentJournal,
) -> Result<(), String> {
    let path = repo
        .git_common_dir()
        .map_err(|error| error.to_string())?
        .join("info/exclude");
    let before = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(format!("revalidate local Git exclude: {error}")),
    };
    if sha256(&before) == journal.local_exclude_after_sha256 {
        return Ok(());
    }
    if sha256(&before) != journal.local_exclude_before_sha256 {
        return Err(
            "local Git exclude changed after review; preservation refs remain intact, regenerate the enrollment plan"
                .into(),
        );
    }
    if !journal.local_exclude_update_required {
        return Ok(());
    }
    let after = local_exclude_after(&before);
    if sha256(&after) != journal.local_exclude_after_sha256 {
        return Err("local Git exclude proposal no longer matches the reviewed digest".into());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("create local Git exclude directory: {error}"))?;
    }
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&temporary, &after)
        .map_err(|error| format!("write local Git exclude replacement: {error}"))?;
    std::fs::rename(&temporary, &path)
        .map_err(|error| format!("replace local Git exclude: {error}"))?;
    Ok(())
}
