//! Preparing and writing a report.

use super::*;

/// Gather local broker state and finalize one report without network, Git,
/// graph, or gate activity.
pub fn prepare_report(
    broker: &mut Broker,
    kind: ReportKind,
    title: &str,
    session_id: Option<i64>,
    include_task: bool,
    captured_at: i64,
) -> Result<PreparedReport, ReportCaptureError> {
    validate_title(title)?;

    let session = session_id
        .map(|id| broker.store().session(id))
        .transpose()?;
    let events = broker
        .store()
        .recent_events(REPORT_RECENT_EVENT_LIMIT as i64, session_id)?;
    let operations = broker
        .store()
        .recent_coordinated_operations(REPORT_RECENT_OPERATION_LIMIT as i64, session_id)?;
    let gate_events = broker
        .store()
        .recent_gate_events(REPORT_RECENT_GATE_LIMIT as i64, session_id)?;
    let gate_rows = gate_events
        .iter()
        .filter_map(gate_observation_from_event)
        .collect::<Vec<_>>();
    let gate_observations = gate_rows
        .iter()
        .map(|(outcome, recorded_at)| ReportGateObservation {
            outcome,
            recorded_at: *recorded_at,
            triggered_by: None,
        })
        .collect::<Vec<_>>();

    let build = crate::version::current_binary_build();
    let mut builder =
        ReportSnapshotBuilder::new(&build, std::env::consts::OS, std::env::consts::ARCH)
            .recent_events(&events)
            .operations(&operations)
            .gate_observations(&gate_observations)
            .include_task(include_task);
    if let Some(session) = session.as_ref() {
        builder = builder.session(session);
    }
    let document = ReportDocument {
        schema_version: REPORT_DOCUMENT_SCHEMA_VERSION,
        kind,
        title: title.to_string(),
        captured_at,
        snapshot: builder.build(),
    };
    let mut bytes = serde_json::to_vec_pretty(&document)?;
    bytes.push(b'\n');
    let sha256 = sha256_hex(&bytes);
    let suggested_filename = format!(
        "{}-{}-{}.json",
        captured_at,
        kind.as_str(),
        title_slug(title)
    );
    Ok(PreparedReport {
        document,
        bytes,
        sha256,
        suggested_filename,
    })
}

/// Publish a prepared report atomically beneath `.aethyme/reports/`.
/// Existing explicit destinations are never replaced.
pub fn write_report_atomic(
    main_root: &Path,
    requested_output: Option<&Path>,
    report: &PreparedReport,
) -> Result<ReportCaptureResult, ReportCaptureError> {
    let reports_root = main_root.join(".aethyme/reports");
    if std::fs::symlink_metadata(&reports_root)
        .is_ok_and(|metadata| metadata.file_type().is_symlink())
    {
        return Err(ReportCaptureError::SymlinkedReportDirectory(
            ".aethyme/reports".into(),
        ));
    }
    std::fs::create_dir_all(&reports_root).map_err(|source| ReportCaptureError::Io {
        action: "create report directory",
        path: ".aethyme/reports".into(),
        source,
    })?;

    let explicit_name = requested_output.map(report_filename).transpose()?;
    let mut collision_index = 0_u32;
    loop {
        let filename = explicit_name.clone().unwrap_or_else(|| {
            if collision_index == 0 {
                report.suggested_filename.clone()
            } else {
                let stem = report
                    .suggested_filename
                    .strip_suffix(".json")
                    .unwrap_or(&report.suggested_filename);
                format!("{stem}-{collision_index}.json")
            }
        });
        let destination = reports_root.join(&filename);
        let relative = format!(".aethyme/reports/{filename}");

        let mut temporary = tempfile::Builder::new()
            .prefix(".report-")
            .tempfile_in(&reports_root)
            .map_err(|source| ReportCaptureError::Io {
                action: "create temporary report",
                path: ".aethyme/reports".into(),
                source,
            })?;
        temporary
            .write_all(&report.bytes)
            .and_then(|()| temporary.as_file().sync_all())
            .map_err(|source| ReportCaptureError::Io {
                action: "write temporary report",
                path: relative.clone(),
                source,
            })?;

        match temporary.persist_noclobber(&destination) {
            Ok(_) => {
                sync_directory(&reports_root)?;
                return Ok(ReportCaptureResult {
                    path: Some(relative),
                    sha256: report.sha256.clone(),
                    bytes: report.bytes.len(),
                });
            }
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                if explicit_name.is_some() {
                    return Err(ReportCaptureError::DestinationExists(relative));
                }
                collision_index = collision_index.saturating_add(1);
            }
            Err(error) => {
                return Err(ReportCaptureError::Io {
                    action: "publish report",
                    path: relative,
                    source: error.error,
                });
            }
        }
    }
}
