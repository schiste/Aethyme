//! Recording which issue a report became.

use super::*;

pub(super) fn parse_issue_identity(
    stdout: &[u8],
    repository: &str,
) -> Result<IssueIdentity, String> {
    let output = std::str::from_utf8(stdout)
        .map_err(|_| "GitHub issue creation returned non-UTF-8 output".to_string())?;
    let url = output
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or_else(|| "GitHub issue creation returned no issue URL".to_string())?;
    if !url.starts_with("https://") || url.chars().any(char::is_whitespace) {
        return Err("GitHub issue creation returned an invalid issue URL".into());
    }
    let path = url
        .split_once("://")
        .map(|(_, remainder)| remainder)
        .and_then(|remainder| remainder.split_once('/').map(|(_, path)| path))
        .ok_or_else(|| "GitHub issue creation returned an invalid issue URL".to_string())?;
    let segments = path.trim_end_matches('/').split('/').collect::<Vec<_>>();
    let repository_parts = repository.split('/').collect::<Vec<_>>();
    if segments.len() < 4
        || segments[segments.len() - 4] != repository_parts[0]
        || segments[segments.len() - 3] != repository_parts[1]
        || segments[segments.len() - 2] != "issues"
    {
        return Err("GitHub issue URL does not match the requested repository".into());
    }
    let number = segments[segments.len() - 1]
        .parse::<u64>()
        .ok()
        .filter(|number| *number > 0)
        .ok_or_else(|| "GitHub issue URL does not contain a valid issue number".to_string())?;
    Ok(IssueIdentity {
        number,
        url: url.into(),
    })
}

pub(super) fn persist_filing_record(
    reports_root: &Path,
    report_digest: &str,
    reviewed_digest: &str,
    repository: &str,
    operation_id: i64,
    identity: &IssueIdentity,
) -> Result<(), ReportFileError> {
    let mut index = load_filing_index(reports_root)?;
    if index.filings.contains_key(report_digest) {
        return Err(ReportFileError::AlreadyFiled {
            digest: report_digest.into(),
        });
    }
    index.filings.insert(
        report_digest.into(),
        json!({
            "repository": repository,
            "operation_id": operation_id,
            "reviewed_digest": reviewed_digest,
            "issue_number": identity.number,
            "issue_url": identity.url,
        }),
    );
    write_filing_index_atomic(reports_root, &index)
}

fn write_filing_index_atomic(
    reports_root: &Path,
    index: &ReportFilingIndex,
) -> Result<(), ReportFileError> {
    let path = reports_root.join(REPORT_FILINGS_FILENAME);
    let mut bytes =
        serde_json::to_vec_pretty(index).map_err(|error| ReportFileError::InvalidArtifact {
            path: format!(".aethyme/reports/{REPORT_FILINGS_FILENAME}"),
            reason: error.to_string(),
        })?;
    bytes.push(b'\n');
    let mut temporary = tempfile::Builder::new()
        .prefix(".report-filing-index-")
        .tempfile_in(reports_root)
        .map_err(|source| ReportFileError::Io {
            action: "create temporary filing index",
            path: ".aethyme/reports".into(),
            source,
        })?;
    temporary
        .write_all(&bytes)
        .and_then(|()| temporary.flush())
        .and_then(|()| temporary.as_file().sync_all())
        .map_err(|source| ReportFileError::Io {
            action: "write temporary filing index",
            path: ".aethyme/reports/<temporary>".into(),
            source,
        })?;
    temporary
        .persist(&path)
        .map_err(|error| ReportFileError::Io {
            action: "publish filing index",
            path: format!(".aethyme/reports/{REPORT_FILINGS_FILENAME}"),
            source: error.error,
        })?;
    std::fs::File::open(reports_root)
        .and_then(|directory| directory.sync_all())
        .map_err(|source| ReportFileError::Io {
            action: "sync report directory",
            path: ".aethyme/reports".into(),
            source,
        })?;
    Ok(())
}
