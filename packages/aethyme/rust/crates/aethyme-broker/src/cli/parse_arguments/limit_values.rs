//! Flags bounding reports, cleanup and resource use.

use super::*;

pub(super) fn cleanup_limit(
    parsed: &mut Parsed,
    arg: &str,
    iter: &mut std::slice::Iter<'_, String>,
) -> Result<bool, UsageError> {
    match arg {
        "--max-minutes" => {
            let value = iter
                .next()
                .ok_or(UsageError::Message("--max-minutes requires a value".into()))?;
            parsed.max_minutes = Some(value.parse().map_err(|_| {
                UsageError::Message("--max-minutes must be a positive integer".into())
            })?);
        }
        "--limit" => {
            let value = iter
                .next()
                .ok_or(UsageError::Message("--limit requires a value".into()))?;
            parsed.limit =
                Some(value.parse().map_err(|_| {
                    UsageError::Message("--limit must be a positive integer".into())
                })?);
        }
        "--closed-before-ms" => {
            let value = iter.next().ok_or(UsageError::Message(
                "--closed-before-ms requires a value".into(),
            ))?;
            parsed.closed_before_ms = Some(value.parse().map_err(|_| {
                UsageError::Message(
                    "--closed-before-ms must be a UTC timestamp in milliseconds".into(),
                )
            })?);
        }
        "--after-session" => {
            let value = iter.next().ok_or(UsageError::Message(
                "--after-session requires a value".into(),
            ))?;
            parsed.cleanup_after_session = Some(value.parse().map_err(|_| {
                UsageError::Message("--after-session must be a non-negative session id".into())
            })?);
        }
        "--keep-days" => {
            let value = iter
                .next()
                .ok_or(UsageError::Message("--keep-days requires a value".into()))?;
            parsed.keep_days = Some(
                value
                    .parse()
                    .map_err(|_| UsageError::Message("--keep-days must be an integer".into()))?,
            );
        }
        "--idle-hours" => {
            let value = iter
                .next()
                .ok_or(UsageError::Message("--idle-hours requires a value".into()))?;
            parsed.idle_hours = Some(value.parse().ok().filter(|hours| *hours > 0).ok_or(
                UsageError::Message("--idle-hours must be a positive whole number".into()),
            )?);
        }
        "--units" => {
            let value = iter
                .next()
                .ok_or(UsageError::Message("--units requires a value".into()))?;
            parsed.units = Some(value.parse().ok().filter(|units| *units > 0).ok_or(
                UsageError::Message("--units must be a positive whole number".into()),
            )?);
        }
        "--kind" => {
            parsed.kind = Some(
                iter.next()
                    .ok_or(UsageError::Message("--kind requires a value".into()))?
                    .clone(),
            )
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub(super) fn report_limit(
    parsed: &mut Parsed,
    arg: &str,
    iter: &mut std::slice::Iter<'_, String>,
) -> Result<bool, UsageError> {
    match arg {
        "--seconds" => {
            let value = iter
                .next()
                .ok_or(UsageError::Message("--seconds requires a value".into()))?;
            parsed.seconds = Some(value.parse().map_err(|_| {
                UsageError::Message("--seconds must be a non-negative integer".into())
            })?);
        }
        "--days" => {
            // `0` is meaningful and not a typo: it asks for all recorded
            // history, which is expressed as having no window at all.
            let value = iter
                .next()
                .ok_or(UsageError::Message("--days requires a value".into()))?;
            parsed.days = Some(value.parse().map_err(|_| {
                UsageError::Message("--days must be a non-negative integer".into())
            })?);
        }
        "--scorecard" => {
            parsed.scorecard = Some(
                iter.next()
                    .ok_or(UsageError::Message(
                        "--scorecard requires a pinned comparison JSON object".into(),
                    ))?
                    .clone(),
            );
        }
        "--window" => {
            parsed.window = Some(
                iter.next()
                    .ok_or(UsageError::Message("--window requires a duration".into()))?
                    .clone(),
            );
        }
        "--format" => {
            parsed.output_format = Some(
                iter.next()
                    .ok_or(UsageError::Message(
                        "--format requires json or table".into(),
                    ))?
                    .clone(),
            );
        }
        "--session-limit" => {
            let value = iter.next().ok_or(UsageError::Message(
                "--session-limit requires a value".into(),
            ))?;
            parsed.session_limit = Some(value.parse().map_err(|_| {
                UsageError::Message("--session-limit must be a non-negative integer".into())
            })?);
        }
        "--pull-request-limit" => {
            let value = iter.next().ok_or(UsageError::Message(
                "--pull-request-limit requires a value".into(),
            ))?;
            parsed.pull_request_limit = Some(value.parse().map_err(|_| {
                UsageError::Message("--pull-request-limit must be a non-negative integer".into())
            })?);
        }
        _ => return Ok(false),
    }
    Ok(true)
}
