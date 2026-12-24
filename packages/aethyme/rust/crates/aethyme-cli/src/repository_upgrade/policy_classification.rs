//! Resolution files and agent policy classification.

use super::*;

pub(super) fn load_resolution_file(
    repo: &Path,
    resolution_file: Option<&Path>,
) -> Result<BTreeMap<String, RepositoryResolutionChoice>, String> {
    let Some(resolution_file) = resolution_file else {
        return Ok(BTreeMap::new());
    };
    let path = if resolution_file.is_absolute() {
        resolution_file.to_path_buf()
    } else {
        repo.join(resolution_file)
    };
    let metadata = std::fs::symlink_metadata(&path)
        .map_err(|error| format!("read resolution file {}: {error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("upgrade resolution file must be a regular non-symlink file".into());
    }
    if metadata.len() > 1024 * 1024 {
        return Err("upgrade resolution file exceeds the 1 MiB limit".into());
    }
    let bytes = std::fs::read(&path)
        .map_err(|error| format!("read resolution file {}: {error}", path.display()))?;
    let parsed: RepositoryResolutionFile = serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid upgrade resolution file: {error}"))?;
    if parsed.schema_version != RESOLUTION_SCHEMA_VERSION {
        return Err(format!(
            "unsupported upgrade resolution schema {}; expected {RESOLUTION_SCHEMA_VERSION}",
            parsed.schema_version
        ));
    }
    if parsed
        .resolutions
        .values()
        .any(|choice| *choice == RepositoryResolutionChoice::Unresolved)
    {
        return Err("resolution files must choose preserve, merge, or replace".into());
    }
    Ok(parsed.resolutions)
}

pub(super) fn marked_policy(content: &str) -> String {
    format!(
        "{}\n{}\n{}",
        aethyme_enhance::BLOCK_BEGIN,
        content.trim_end(),
        aethyme_enhance::BLOCK_END
    )
}

pub(super) fn classify_policy(
    repo: &Path,
    relative: &str,
) -> Result<RepositoryCustomizationClassification, String> {
    let path = repo.join(relative);
    if !path.exists() {
        return Ok(RepositoryCustomizationClassification::Missing);
    }
    let existing = std::fs::read_to_string(&path)
        .map_err(|error| format!("inspect policy {relative}: {error}"))?;
    let begin_count = existing.matches(aethyme_enhance::BLOCK_BEGIN).count();
    let end_count = existing.matches(aethyme_enhance::BLOCK_END).count();
    let ordered_markers = existing
        .find(aethyme_enhance::BLOCK_BEGIN)
        .zip(existing.find(aethyme_enhance::BLOCK_END))
        .map(|(begin, end)| begin < end)
        .unwrap_or(false);
    if begin_count == 1 && end_count == 1 && ordered_markers {
        return Ok(RepositoryCustomizationClassification::ManagedBlock);
    }
    // A whole generated document whose body still matches its own
    // `policy-sha256` receipt was written by Aethyme and never hand-edited,
    // even when it predates the current template or overrides.
    if aethyme_enhance::agents::is_unedited_generated_policy(&existing) {
        return Ok(RepositoryCustomizationClassification::KnownGenerated);
    }
    let current = aethyme_enhance::agents::render_agents_document(Some(repo))?;
    let base = aethyme_enhance::agents::render_agents_document(None)?;
    if [
        current.as_str(),
        base.as_str(),
        aethyme_enhance::templates::AGENTS_MD,
    ]
    .iter()
    .any(|known| existing == *known)
    {
        Ok(RepositoryCustomizationClassification::KnownGenerated)
    } else {
        Ok(RepositoryCustomizationClassification::Customized)
    }
}
