//! Flags of coordinated operations, watches and merge chains.

use super::*;

pub(super) fn operation_value(
    parsed: &mut Parsed,
    arg: &str,
    iter: &mut std::slice::Iter<'_, String>,
) -> Result<bool, UsageError> {
    match arg {
        "--cmd" => {
            parsed.cmd = Some(
                iter.next()
                    .ok_or(UsageError::Message("--cmd requires a value".into()))?
                    .clone(),
            )
        }
        "--target" => {
            parsed.target = Some(
                iter.next()
                    .ok_or(UsageError::Message("--target requires a value".into()))?
                    .clone(),
            )
        }
        "--repo" => {
            parsed.repository = Some(
                iter.next()
                    .ok_or(UsageError::Message("--repo requires owner/name".into()))?
                    .clone(),
            )
        }
        "--scope" => {
            parsed.scope = Some(
                iter.next()
                    .ok_or(UsageError::Message("--scope requires a value".into()))?
                    .clone(),
            )
        }
        "--effect" => {
            parsed.effect = Some(
                iter.next()
                    .ok_or(UsageError::Message("--effect requires a value".into()))?
                    .clone(),
            )
        }
        "--outcome" => {
            parsed.outcome = Some(
                iter.next()
                    .ok_or(UsageError::Message("--outcome requires a value".into()))?
                    .clone(),
            )
        }
        "--status" => {
            parsed.status = Some(
                iter.next()
                    .ok_or(UsageError::Message("--status requires a value".into()))?
                    .clone(),
            )
        }
        "--operation" => {
            let value = iter
                .next()
                .ok_or(UsageError::Message("--operation requires a value".into()))?;
            parsed.operation = Some(value.clone());
        }
        "--confirm" => {
            parsed.confirm = Some(
                iter.next()
                    .ok_or(UsageError::Message("--confirm requires a value".into()))?
                    .clone(),
            )
        }
        "--error-code" => {
            parsed.error_code = Some(
                iter.next()
                    .ok_or(UsageError::Message("--error-code requires a value".into()))?
                    .clone(),
            )
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub(super) fn watch_value(
    parsed: &mut Parsed,
    arg: &str,
    iter: &mut std::slice::Iter<'_, String>,
) -> Result<bool, UsageError> {
    match arg {
        "--provider" => {
            parsed.provider = Some(
                iter.next()
                    .ok_or(UsageError::Message("--provider requires a value".into()))?
                    .clone(),
            )
        }
        "--adapter" => {
            parsed.adapter = Some(
                iter.next()
                    .ok_or(UsageError::Message("--adapter requires a value".into()))?
                    .clone(),
            )
        }
        "--worker" => {
            parsed.worker = Some(
                iter.next()
                    .ok_or(UsageError::Message("--worker requires a value".into()))?
                    .clone(),
            )
        }
        "--policy" => {
            parsed.policy = Some(
                iter.next()
                    .ok_or(UsageError::Message("--policy requires a value".into()))?
                    .clone(),
            )
        }
        "--watch" => {
            let value = iter
                .next()
                .ok_or(UsageError::Message("--watch requires a value".into()))?;
            parsed.watch_id =
                Some(value.parse().map_err(|_| {
                    UsageError::Message("--watch must be an integer watch id".into())
                })?);
        }
        "--repo-watch" => {
            let value = iter
                .next()
                .ok_or(UsageError::Message("--repo-watch requires a value".into()))?;
            parsed.repo_watch_id = Some(value.parse().map_err(|_| {
                UsageError::Message("--repo-watch must be an integer repository watch id".into())
            })?);
        }
        "--generation" => {
            let value = iter
                .next()
                .ok_or(UsageError::Message("--generation requires a value".into()))?;
            parsed.generation = Some(
                value
                    .parse()
                    .map_err(|_| UsageError::Message("--generation must be an integer".into()))?,
            );
        }
        "--events" => {
            parsed.events = Some(
                iter.next()
                    .ok_or(UsageError::Message("--events requires a value".into()))?
                    .clone(),
            )
        }
        "--exclude-authors" => {
            parsed.exclude_authors = Some(
                iter.next()
                    .ok_or(UsageError::Message(
                        "--exclude-authors requires a comma-separated list of logins".into(),
                    ))?
                    .clone(),
            );
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub(super) fn chain_value(
    parsed: &mut Parsed,
    arg: &str,
    iter: &mut std::slice::Iter<'_, String>,
) -> Result<bool, UsageError> {
    match arg {
        flag @ ("--merge-method" | "--poll-seconds" | "--checks-timeout" | "--main-timeout"
        | "--dispatch-after" | "--gates-workflow") => {
            let value = iter
                .next()
                .ok_or(UsageError::Message(format!("{flag} requires a value")))?;
            parsed.merge_chain.set(flag, value)?;
        }
        "--timeout" => {
            let value = iter
                .next()
                .ok_or(UsageError::Message("--timeout requires seconds".into()))?;
            parsed.timeout_seconds = Some(value.parse().map_err(|_| {
                UsageError::Message("--timeout must be a whole number of seconds".into())
            })?);
        }
        "--ttl" => {
            let value = iter
                .next()
                .ok_or(UsageError::Message("--ttl requires a value".into()))?;
            parsed.ttl_seconds = Some(value.parse().map_err(|_| {
                UsageError::Message("--ttl must be an integer number of seconds".into())
            })?);
        }
        "--queue-timeout" => {
            let value = iter.next().ok_or(UsageError::Message(
                "--queue-timeout requires a value in seconds".into(),
            ))?;
            parsed.queue_timeout_seconds = Some(value.parse().map_err(|_| {
                UsageError::Message("--queue-timeout must be an integer number of seconds".into())
            })?);
        }
        "--wait" => {
            parsed.wait = Some(
                iter.next()
                    .ok_or(UsageError::Message("--wait requires a duration".into()))?
                    .clone(),
            )
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub(super) fn request_value(
    parsed: &mut Parsed,
    arg: &str,
    iter: &mut std::slice::Iter<'_, String>,
) -> Result<bool, UsageError> {
    match arg {
        "--service-directory" | "--request-key" | "--deadline-ms" => {
            if parsed
                .given_flags
                .iter()
                .filter(|flag| flag.as_str() == arg)
                .count()
                != 1
            {
                return Err(UsageError::Message(format!("{arg} must not be repeated")));
            }
            let value = iter
                .next()
                .filter(|value| !value.is_empty())
                .ok_or_else(|| UsageError::Message(format!("{arg} requires a nonempty value")))?;
            match arg {
                "--service-directory" => parsed.service_directory = Some(value.into()),
                "--request-key" => parsed.request_key = Some(value.clone()),
                _ => {
                    parsed.deadline_ms = Some(value.parse().map_err(|_| {
                        UsageError::Message(
                            "--deadline-ms requires integer UTC milliseconds".into(),
                        )
                    })?)
                }
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}
