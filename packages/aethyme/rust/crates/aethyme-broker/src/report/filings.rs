//! The index of filed reports.

use super::*;

pub(super) fn load_filed_digests(
    reports_root: &Path,
) -> Result<BTreeSet<String>, ReportCaptureError> {
    Ok(load_filing_index(reports_root)?
        .filings
        .into_keys()
        .collect())
}

pub(crate) fn load_filing_index(
    reports_root: &Path,
) -> Result<ReportFilingIndex, ReportCaptureError> {
    let path = reports_root.join(REPORT_FILINGS_FILENAME);
    let relative = format!(".aethyme/reports/{REPORT_FILINGS_FILENAME}");
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ReportFilingIndex {
                schema_version: REPORT_FILINGS_SCHEMA_VERSION,
                filings: BTreeMap::new(),
            });
        }
        Err(source) => {
            return Err(ReportCaptureError::Io {
                action: "inspect report filing index",
                path: relative,
                source,
            });
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(ReportCaptureError::InvalidReport {
            path: relative,
            reason: "filing index must be a regular file".into(),
        });
    }
    if metadata.len() > REPORT_MAX_BYTES {
        return Err(ReportCaptureError::InvalidReport {
            path: relative,
            reason: format!("filing index exceeds {REPORT_MAX_BYTES} bytes"),
        });
    }
    let bytes = std::fs::read(&path).map_err(|source| ReportCaptureError::Io {
        action: "read report filing index",
        path: relative.clone(),
        source,
    })?;
    let index = serde_json::from_slice::<ReportFilingIndex>(&bytes).map_err(|_| {
        ReportCaptureError::InvalidReport {
            path: relative.clone(),
            reason: "invalid filing index JSON or schema shape".into(),
        }
    })?;
    if index.schema_version != REPORT_FILINGS_SCHEMA_VERSION {
        return Err(ReportCaptureError::InvalidReport {
            path: relative,
            reason: format!(
                "unsupported filing index schema {}; expected {}",
                index.schema_version, REPORT_FILINGS_SCHEMA_VERSION
            ),
        });
    }
    for digest in index.filings.keys() {
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(ReportCaptureError::InvalidReport {
                path: format!(".aethyme/reports/{REPORT_FILINGS_FILENAME}"),
                reason: "filing index contains an invalid digest key".into(),
            });
        }
    }
    Ok(index)
}
