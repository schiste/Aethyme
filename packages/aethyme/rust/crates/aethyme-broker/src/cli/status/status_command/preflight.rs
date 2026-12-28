//! The flag combinations `broker status` refuses, in the order it reports
//! them.

use super::*;

/// The first conflict among the requested views, or else the first pairwise
/// one.
pub(super) fn check_status_flags(parsed: &Parsed) -> Result<(), UsageError> {
    check_view_flags(parsed)?;
    check_paired_flags(parsed)
}

fn check_view_flags(parsed: &Parsed) -> Result<(), UsageError> {
    if parsed.session_view
        && (!parsed.json
            || parsed.session.is_none()
            || parsed.full
            || parsed.summary
            || parsed.refresh)
    {
        return Err(status_flag_error(
            parsed,
            "--session-view requires --session <id> and --json, and cannot be combined with --full, --summary or --refresh",
        ));
    }
    if parsed.full
        && (parsed.compact
            || parsed.summary
            || parsed.session.is_some()
            || parsed.status_revision.is_some())
    {
        return Err(status_flag_error(
            parsed,
            "--full cannot be combined with --compact, --summary, --session or --since-revision",
        ));
    }
    if parsed.status_revision.is_some() && (!parsed.json || parsed.summary || parsed.refresh) {
        return Err(status_flag_error(
            parsed,
            "--since-revision requires JSON compact status and cannot be combined with --summary or --refresh",
        ));
    }
    if parsed.session.is_some() && (parsed.summary || parsed.refresh) {
        return Err(status_flag_error(
            parsed,
            "--session cannot be combined with --summary or --refresh",
        ));
    }
    Ok(())
}

fn check_paired_flags(parsed: &Parsed) -> Result<(), UsageError> {
    if parsed.refresh && parsed.summary {
        return Err(status_flag_error(
            parsed,
            "--refresh and --summary cannot be combined",
        ));
    }
    if parsed.compact && parsed.summary {
        return Err(status_flag_error(
            parsed,
            "--compact and --summary cannot be combined",
        ));
    }
    if parsed.compact && parsed.refresh {
        return Err(status_flag_error(
            parsed,
            "--compact and --refresh cannot be combined",
        ));
    }
    if parsed.refresh && parsed.read_only_snapshot {
        return Err(read_only_refusal(
            parsed,
            "`--refresh`",
            "run `aethyme broker status` without --refresh",
        ));
    }
    Ok(())
}
