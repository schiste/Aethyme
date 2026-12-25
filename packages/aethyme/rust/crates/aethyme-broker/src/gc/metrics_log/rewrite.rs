//! Rewriting the log without the expired rows.

use super::*;

pub(in super::super) enum MetricsRewrite {
    Complete(Option<GcFileCandidate>),
    Deferred,
}

pub(in super::super) fn metrics_rewrite(
    main_root: &Path,
    cutoff: i64,
    blockers: &mut Vec<GcBlocker>,
    deadline: Option<Instant>,
) -> Result<MetricsRewrite, BrokerOpError> {
    let relative = crate::retention::COMMAND_METRICS_LOG;
    let path = main_root.join(relative);
    if deadline_expired(deadline) {
        return Ok(MetricsRewrite::Deferred);
    }
    if std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        blockers.push(GcBlocker {
            kind: "command_metrics".into(),
            id: None,
            reason: format!("{relative} is a symlink and is never rewritten by GC"),
        });
        return Ok(MetricsRewrite::Complete(None));
    }
    let mut file = match open_regular_file_nonblocking(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(MetricsRewrite::Complete(None));
        }
        Err(error) => {
            blockers.push(GcBlocker {
                kind: "command_metrics".into(),
                id: None,
                reason: format!("cannot inspect {relative}: {error}"),
            });
            return Ok(MetricsRewrite::Deferred);
        }
    };
    let opened = file.metadata().map_err(|source| crate::BrokerError::Io {
        path: path.clone(),
        source,
    })?;
    let before_path =
        std::fs::symlink_metadata(&path).map_err(|source| crate::BrokerError::Io {
            path: path.clone(),
            source,
        })?;
    if !same_regular_file_version(&opened, &before_path) || deadline_expired(deadline) {
        return Ok(MetricsRewrite::Deferred);
    }
    let bytes = match read_all_until_with_clock(&mut file, deadline, Instant::now) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(MetricsRewrite::Deferred),
        Err(error) => {
            blockers.push(GcBlocker {
                kind: "command_metrics".into(),
                id: None,
                reason: format!("cannot inspect {relative}: {error}"),
            });
            return Ok(MetricsRewrite::Deferred);
        }
    };
    let after_open = file.metadata().map_err(|source| crate::BrokerError::Io {
        path: path.clone(),
        source,
    })?;
    let after_path = std::fs::symlink_metadata(&path).map_err(|source| crate::BrokerError::Io {
        path: path.clone(),
        source,
    })?;
    if deadline_expired(deadline)
        || !same_regular_file_version(&opened, &after_open)
        || !same_regular_file_version(&opened, &after_path)
        || bytes.len() as u64 != opened.len()
    {
        return Ok(MetricsRewrite::Deferred);
    }
    let Some((after, removed, malformed_lines)) =
        retained_metric_bytes_until(&bytes, cutoff, deadline)
    else {
        return Ok(MetricsRewrite::Deferred);
    };
    if deadline.is_some() && malformed_lines > 0 {
        // Health only needs a conservative blocker. Keep this summary bounded
        // instead of allocating one blocker per malformed input line.
        blockers.push(GcBlocker {
            kind: "command_metric_line".into(),
            id: None,
            reason: format!(
                "retained {malformed_lines} malformed or timestamp-free command metric line(s)"
            ),
        });
    } else {
        // Preserve the full-GC report's historical one-blocker-per-line shape.
        for _ in 0..malformed_lines {
            blockers.push(GcBlocker {
                kind: "command_metric_line".into(),
                id: None,
                reason: "retained one malformed or timestamp-free command metric line".into(),
            });
        }
    }
    if !removed {
        return Ok(MetricsRewrite::Complete(None));
    }
    Ok(MetricsRewrite::Complete(Some(GcFileCandidate {
        path: relative.into(),
        action: GcFileAction::Rewrite,
        before_sha256: sha256(&bytes),
        after_sha256: Some(sha256(&after)),
        bytes_before: bytes.len() as u64,
        bytes_after: after.len() as u64,
        source_row_ids: Vec::new(),
    })))
}
