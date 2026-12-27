//! Staging the retained rows, resuming where possible.

use super::*;

/// Drop rows with `ts < cutoff` from the log at `path`, unattended: stage
/// without the lock until `deadline`, then publish under it. Staging resumes
/// from `resume` when it still matches. Returns the outcome and the log
/// offset staging resumed from.
pub(in super::super) fn trim_expired_rows_resuming(
    main_root: &Path,
    path: &Path,
    cutoff: i64,
    deadline: Instant,
    resume: Option<&StagingResume>,
) -> io::Result<(UnattendedTrim, u64)> {
    if cfg!(not(unix)) {
        return Ok((UnattendedTrim::Unsupported, 0));
    }
    let staging = {
        let _span = crate::phase_telemetry::span("command_metrics_trim_stage");
        stage_retained_rows_resuming(path, cutoff, deadline, resume)?
    };
    let outcome = match staging.result {
        Ok(staged) => {
            let _span = crate::phase_telemetry::span("command_metrics_trim_publish");
            publish_staged_rows(
                main_root,
                path,
                cutoff,
                staged,
                TRIM_MAX_ATTEMPTS,
                TAIL_SETTLE,
                &mut |_| {},
            )?
        }
        Err(done) => done,
    };
    Ok((outcome, staging.resumed_from_bytes))
}

/// [`trim_expired_rows_resuming`] from the log's first byte.
#[cfg(test)]
pub(in super::super) fn trim_expired_rows_unattended(
    main_root: &Path,
    path: &Path,
    cutoff: i64,
    deadline: Instant,
) -> io::Result<UnattendedTrim> {
    trim_expired_rows_resuming(main_root, path, cutoff, deadline, None).map(|(trim, _)| trim)
}

/// [`stage_retained_rows_resuming`] from the log's first byte.
#[cfg(test)]
pub(in super::super) fn stage_retained_rows(
    path: &Path,
    cutoff: i64,
    deadline: Instant,
) -> io::Result<Result<StagedLog, UnattendedTrim>> {
    stage_retained_rows_resuming(path, cutoff, deadline, None).map(|staging| staging.result)
}

/// Write the rows of the log's whole lines that `cutoff` keeps to a
/// temporary beside it, without the append lock: continuing `resume`'s
/// temporary when it still matches, else a new one. An unterminated last
/// line (a row being written) is left to the locked phase. `Err` carries an
/// outcome that needs no locked phase. A recorded temporary that is not
/// resumed is removed.
pub(in super::super) fn stage_retained_rows_resuming(
    path: &Path,
    cutoff: i64,
    deadline: Instant,
    resume: Option<&StagingResume>,
) -> io::Result<Staging> {
    stage_retained_rows_checking(path, cutoff, resume, STAGE_DEADLINE_CHECK_ROWS, &mut || {
        Instant::now() >= deadline
    })
}
