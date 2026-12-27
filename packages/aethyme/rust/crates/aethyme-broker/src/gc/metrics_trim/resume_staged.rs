//! Resuming a staged temporary.

use super::*;

/// `resume`'s temporary and progress, when the record still matches the log
/// staging opened (`opened`, read through `source`) and the temporary.
pub(super) fn resume_staged_temporary(
    path: &Path,
    source: &mut File,
    opened: &std::fs::Metadata,
    cutoff: i64,
    resume: &StagingResume,
) -> io::Result<Option<(tempfile::NamedTempFile, StagingProgress)>> {
    let Some(temporary_path) = resume.temporary_path(path) else {
        return Ok(None);
    };
    // Rows staged under a later cutoff than this one may have been removed
    // where this cutoff keeps them.
    if resume.cutoff > cutoff || resume.source_offset == 0 || !resume.describes(opened) {
        return Ok(None);
    }
    if source_fingerprint(source, resume.source_offset)? != resume.fingerprint {
        return Ok(None);
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let Ok(file) = options.open(&temporary_path) else {
        return Ok(None);
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() != resume.staged_bytes {
        return Ok(None);
    }
    // Touched, so a sweep that judges temporaries by age sees it in use.
    let _ = file.set_modified(std::time::SystemTime::now());
    let temporary = tempfile::NamedTempFile::from_parts(
        file,
        tempfile::TempPath::try_from_path(temporary_path)?,
    );
    Ok(Some((
        temporary,
        StagingProgress {
            staged_len: resume.source_offset,
            staged_after: resume.staged_bytes,
            rows: RowCounts {
                removed: resume.removed,
                kept: resume.kept,
            },
            newest: resume.newest,
        },
    )))
}
