//! Publishing a control file.

use super::*;

pub(super) fn publish_control_file_with_root_guard(
    root: &File,
    final_name: &CStr,
    scratch_name: &CStr,
    bytes: &[u8],
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<FileIdentity> {
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(invalid_record(
            "fresh-stage control record exceeds its size limit",
        ));
    }
    if let Some(existing) = read_component(root.as_raw_fd(), final_name)? {
        if existing.bytes != bytes {
            return Err(invalid_record("fresh-stage control record already differs"));
        }
        return Ok(existing.identity);
    }
    if let Some(scratch) = read_component(root.as_raw_fd(), scratch_name)? {
        if scratch.bytes == bytes {
            ensure_component_identity(root.as_raw_fd(), scratch_name, scratch.identity)?;
        } else {
            validate_root()?;
            remove_scratch(root.as_raw_fd(), scratch_name, &scratch)?;
            root.sync_all()?;
            return Err(invalid_record("fresh-stage control scratch was incomplete"));
        }
    } else {
        validate_root()?;
        let mut scratch = create_regular_exclusive(root.as_raw_fd(), scratch_name)?;
        validate_root()?;
        scratch.write_all(bytes)?;
        scratch.sync_all()?;
        let metadata = scratch.metadata()?;
        if !is_private_owned_file(&metadata) || metadata.len() != bytes.len() as u64 {
            return Err(invalid_record("fresh-stage control scratch is invalid"));
        }
        drop(scratch);
    }
    let scratch = read_component(root.as_raw_fd(), scratch_name)?
        .ok_or_else(|| invalid_record("fresh-stage control scratch disappeared"))?;
    if scratch.bytes != bytes {
        return Err(invalid_record("fresh-stage control scratch changed"));
    }
    ensure_component_identity(root.as_raw_fd(), scratch_name, scratch.identity)?;
    root.sync_all()?;
    validate_root()?;
    rename_noreplace(root.as_raw_fd(), scratch_name, root.as_raw_fd(), final_name)?;
    root.sync_all()?;
    let published = read_component(root.as_raw_fd(), final_name)?
        .ok_or_else(|| invalid_record("fresh-stage control record disappeared"))?;
    if published.bytes != bytes || published.identity != scratch.identity {
        return Err(invalid_record("fresh-stage control record was replaced"));
    }
    Ok(published.identity)
}
