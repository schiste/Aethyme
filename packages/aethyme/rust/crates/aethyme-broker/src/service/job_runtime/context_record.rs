//! The saved context's digest and volume identifiers.

use super::*;

pub(super) fn context_digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The volume UUIDs recorded for exactly `context_bytes`, if any. Anything
/// unusable reads as none, which keeps the exact device comparison.
pub(super) fn read_context_volumes(
    directory: &Path,
    context_bytes: &[u8],
) -> Option<ContextVolumes> {
    let file = private_file(&directory.join(CONTEXT_VOLUMES)).ok()?;
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 4096 {
        return None;
    }
    let volumes: ContextVolumes = serde_json::from_slice(&bytes).ok()?;
    (volumes.schema_version == 1 && volumes.context_sha256 == context_digest(context_bytes))
        .then_some(volumes)
}

pub(super) fn write_context_volumes(
    directory: &RuntimeDirectory,
    volumes: &ContextVolumes,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(volumes)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory.path())?;
    temporary.write_all(&bytes)?;
    temporary.as_file().sync_all()?;
    directory.validate()?;
    temporary
        .persist(directory.path().join(CONTEXT_VOLUMES))
        .map_err(|error| error.error)?;
    File::open(directory.path())?.sync_all()
}

pub(super) fn live_context_volumes(
    directory: &RuntimeDirectory,
    repository: &Repository,
) -> ContextVolumes {
    let runtime = directory.identity();
    ContextVolumes {
        schema_version: 1,
        context_sha256: String::new(),
        runtime: crate::volume_identity::volume_identity(
            directory.path(),
            runtime.device,
            runtime.inode,
        )
        .uuid(),
        root: crate::volume_identity::volume_identity(
            &repository.root,
            repository.root_identity.device,
            repository.root_identity.inode,
        )
        .uuid(),
        common: crate::volume_identity::volume_identity(
            &repository.common_dir,
            repository.common_identity.device,
            repository.common_identity.inode,
        )
        .uuid(),
    }
}
