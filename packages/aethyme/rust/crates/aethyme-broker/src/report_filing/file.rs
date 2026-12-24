//! Filing one reviewed report as an issue.

use super::*;

/// File one reviewed F4 render. The confirmed digest covers the exact
/// title, Markdown body, form provenance, and report provenance being filed.
pub fn file_reviewed_report(
    broker: &mut Broker,
    session_id: i64,
    requested: &Path,
    repository: &str,
    confirmed_digest: &str,
) -> Result<ReportFileResult, ReportFileError> {
    validate_confirmation(confirmed_digest)?;
    let reports_root = broker.main_root().join(".aethyme/reports");
    ensure_safe_reports_directory(&reports_root)?;
    let (path, relative) = reviewed_report_path(&reports_root, requested)?;
    let bytes = read_reviewed_report(&path, &relative)?;
    let digest = sha256_hex(&bytes);
    if digest != confirmed_digest {
        return Err(ReportFileError::DigestMismatch {
            expected: confirmed_digest.into(),
            actual: digest,
        });
    }
    let artifact = parse_reviewed_report(&bytes, &relative)?;
    validate_reviewed_report(&artifact)?;

    let index = load_filing_index(&reports_root)?;
    if index.filings.contains_key(&artifact.report_digest) {
        return Err(ReportFileError::AlreadyFiled {
            digest: artifact.report_digest,
        });
    }
    let coordination_key = crate::resolve_github_target(repository, &[])
        .map_err(BrokerOpError::from)?
        .coordination_key;
    let filing_scope = format!("report:{}", artifact.report_digest);
    if let Some(operation) = broker
        .store()
        .coordinated_operations()?
        .into_iter()
        .rev()
        // Any successful filing for this digest bars another, not merely the most
        // recent operation for it. A later failed or abandoned attempt does not
        // un-create the issue the successful one already opened, so it must not
        // mask that success and re-authorize a duplicate.
        .find(|operation| {
            operation.repository == coordination_key
                && operation.scope == filing_scope
                && matches!(
                    operation.status,
                    OperationStatus::Succeeded | OperationStatus::ReconciledSucceeded
                )
        })
    {
        return Err(ReportFileError::PreviouslyCompleted {
            digest: artifact.report_digest,
            operation_id: operation.id,
            status: operation.status.as_str(),
        });
    }

    let mut body_file = tempfile::Builder::new()
        .prefix(".report-file-")
        .tempfile_in(&reports_root)
        .map_err(|source| ReportFileError::Io {
            action: "create temporary issue body",
            path: ".aethyme/reports".into(),
            source,
        })?;
    body_file
        .write_all(artifact.markdown.as_bytes())
        .and_then(|()| body_file.flush())
        .and_then(|()| body_file.as_file().sync_all())
        .map_err(|source| ReportFileError::Io {
            action: "write temporary issue body",
            path: ".aethyme/reports/<temporary>".into(),
            source,
        })?;

    let session = broker.store().session(session_id)?;
    let request = CoordinatedCommand {
        session_id,
        provider: OperationProvider::Github,
        repository: Some(repository.into()),
        resolved_target: None,
        scope: Some(filing_scope),
        declared_effect: Some(OperationEffect::Write),
        destructive_confirmed: false,
        cross_session: None,
        ref_write_acknowledged: false,
        authorization_reason: Some(format!(
            "file reviewed report confirmed by SHA-256 {digest}"
        )),
        args: vec![
            "issue".into(),
            "create".into(),
            "--title".into(),
            artifact.issue_title.clone(),
            "--body-file".into(),
            body_file.path().to_string_lossy().into_owned(),
        ],
    };

    let mut filed_identity = None;
    let operation_report = broker.run_coordinated_operation_at_with_hooks(
        request,
        Path::new(&session.worktree_path),
        crate::QueueWait::Forever,
        || {
            let index = load_filing_index(&reports_root).map_err(|error| error.to_string())?;
            if index.filings.contains_key(&artifact.report_digest) {
                return Err(format!(
                    "reviewed report digest {} is already filed",
                    artifact.report_digest
                ));
            }
            Ok(())
        },
        |output, operation_id| {
            if output.stdout_truncated {
                return Err(
                    "provider stdout exceeded the capture limit; issue identity is incomplete"
                        .into(),
                );
            }
            let identity = parse_issue_identity(&output.stdout, repository)?;
            persist_filing_record(
                &reports_root,
                &artifact.report_digest,
                &digest,
                repository,
                operation_id,
                &identity,
            )
            .map_err(|error| error.to_string())?;
            filed_identity = Some(identity.clone());
            Ok(Some(json!({
                "kind": "github_issue",
                "report_digest": artifact.report_digest,
                "reviewed_digest": digest,
                "issue_number": identity.number,
                "issue_url": identity.url,
            })))
        },
    )?;

    if operation_report.operation.status == OperationStatus::Succeeded {
        let identity = filed_identity.ok_or_else(|| ReportFileError::InvalidArtifact {
            path: relative.clone(),
            reason: "coordinated success did not return an issue identity".into(),
        })?;
        Ok(ReportFileResult {
            schema_version: REPORT_FILE_SCHEMA_VERSION,
            path: relative,
            digest,
            report_digest: artifact.report_digest,
            repository: repository.into(),
            operation_id: operation_report.operation.id,
            operation_status: operation_report.operation.status,
            state: ReportFileState::Filed,
            issue_number: Some(identity.number),
            issue_url: Some(identity.url),
        })
    } else {
        Ok(ReportFileResult {
            schema_version: REPORT_FILE_SCHEMA_VERSION,
            path: relative,
            digest,
            report_digest: artifact.report_digest,
            repository: repository.into(),
            operation_id: operation_report.operation.id,
            operation_status: operation_report.operation.status,
            state: ReportFileState::ReconciliationRequired,
            issue_number: None,
            issue_url: None,
        })
    }
}
