//! Flags naming sessions and describing their work.

use super::*;

pub(super) fn session_target(
    parsed: &mut Parsed,
    arg: &str,
    iter: &mut std::slice::Iter<'_, String>,
) -> Result<bool, UsageError> {
    match arg {
        "--session" => {
            let value = iter
                .next()
                .ok_or(UsageError::Message("--session requires a value".into()))?;
            parsed.session = Some(value.parse().map_err(|_| {
                UsageError::Message("--session must be an integer session id".into())
            })?);
        }
        "--to-session" => {
            let value = iter
                .next()
                .ok_or(UsageError::Message("--to-session requires a value".into()))?;
            parsed.to_session = Some(value.parse().map_err(|_| {
                UsageError::Message("--to-session must be an integer session id".into())
            })?);
        }
        "--cross-session" => {
            let value = iter.next().ok_or(UsageError::Message(
                "--cross-session requires a session id".into(),
            ))?;
            parsed.cross_session = Some(value.parse().map_err(|_| {
                UsageError::Message("--cross-session must be an integer session id".into())
            })?);
        }
        "--stack-on" => {
            let value = iter.next().ok_or(UsageError::Message(
                "--stack-on requires a session id".into(),
            ))?;
            parsed.stack_on = Some(value.parse().map_err(|_| {
                UsageError::Message("--stack-on must be an integer session id".into())
            })?);
        }
        "--duplicate-of" => {
            parsed.duplicate_of = Some(
                iter.next()
                    .and_then(|raw| raw.parse::<i64>().ok().filter(|id| *id > 0))
                    .ok_or(UsageError::Message(
                        "--duplicate-of requires a positive session id".into(),
                    ))?,
            );
        }
        "--pr" => {
            let value = iter
                .next()
                .ok_or(UsageError::Message("--pr requires a value".into()))?;
            parsed.pr_number =
                Some(value.parse().map_err(|_| {
                    UsageError::Message("--pr must be an integer PR number".into())
                })?);
        }
        "--pull-request" => {
            let value = iter.next().ok_or(UsageError::Message(
                "--pull-request requires a positive integer".into(),
            ))?;
            let number = value.parse::<i64>().map_err(|_| {
                UsageError::Message("--pull-request must be a positive integer".into())
            })?;
            if number <= 0 {
                return Err(UsageError::Message(
                    "--pull-request must be a positive integer".into(),
                ));
            }
            parsed.pull_request = Some(number);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub(super) fn session_description(
    parsed: &mut Parsed,
    arg: &str,
    iter: &mut std::slice::Iter<'_, String>,
) -> Result<bool, UsageError> {
    match arg {
        "--task" | "--set" => {
            let text = iter
                .next()
                .ok_or(UsageError::Message(format!("{arg} requires a value")))?
                .trim();
            if text.is_empty() {
                return Err(UsageError::Message(format!(
                    "{arg} cannot be blank: say what the session is for"
                )));
            }
            parsed.task = Some(text.to_owned());
        }
        "--agent" => {
            parsed.agent = Some(
                iter.next()
                    .ok_or(UsageError::Message("--agent requires a value".into()))?
                    .clone(),
            )
        }
        "--repo-name" => {
            parsed.repo_name = Some(
                iter.next()
                    .ok_or(UsageError::Message("--repo-name requires a value".into()))?
                    .clone(),
            )
        }
        "--tab-name" => {
            parsed.tab_name = Some(
                iter.next()
                    .ok_or(UsageError::Message("--tab-name requires a value".into()))?
                    .clone(),
            )
        }
        "--short-name" => {
            parsed.short_name = Some(
                iter.next()
                    .ok_or(UsageError::Message("--short-name requires a value".into()))?
                    .clone(),
            )
        }
        "--ai-provider" => {
            parsed.ai_provider = Some(
                iter.next()
                    .ok_or(UsageError::Message("--ai-provider requires a value".into()))?
                    .clone(),
            )
        }
        "--path" => parsed.planned_paths.push(
            iter.next()
                .ok_or(UsageError::Message(
                    "--path requires a repository-relative path".into(),
                ))?
                .clone(),
        ),
        // Repeatable: a session may name several targets up front.
        // `--scope` is already the coordinated-operation resource, so the
        // session's own targets are claimed, parallel to `leases claim`.
        "--claim" => parsed.declared_scopes.push(
            iter.next()
                .ok_or(UsageError::Message(
                    "--claim requires kind:value[=operation], e.g. symbol:Name=replace".into(),
                ))?
                .clone(),
        ),
        "--reason" => {
            parsed.reason = Some(
                iter.next()
                    .ok_or(UsageError::Message("--reason requires a value".into()))?
                    .clone(),
            )
        }
        "--message" => {
            parsed.message = Some(
                iter.next()
                    .ok_or(UsageError::Message("--message requires a value".into()))?
                    .clone(),
            );
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub(super) fn note_value(
    parsed: &mut Parsed,
    arg: &str,
    iter: &mut std::slice::Iter<'_, String>,
) -> Result<bool, UsageError> {
    match arg {
        "--from" => {
            parsed.note_from = Some(
                iter.next()
                    .ok_or(UsageError::Message(
                        "--from requires automation:<name>".into(),
                    ))?
                    .clone(),
            )
        }
        "--automation-id" => {
            let value = iter.next().ok_or(UsageError::Message(
                "--automation-id requires a value".into(),
            ))?;
            parsed.automation_note_id = Some(value.parse().map_err(|_| {
                UsageError::Message("--automation-id must be an integer note id".into())
            })?);
        }
        "--id" => {
            let value = iter
                .next()
                .ok_or(UsageError::Message("--id requires a value".into()))?;
            parsed.note_id = Some(
                value
                    .parse()
                    .map_err(|_| UsageError::Message("--id must be an integer note id".into()))?,
            );
        }
        "--receipt" => {
            parsed.exec_receipt = Some(
                iter.next()
                    .ok_or(UsageError::Message("--receipt requires a value".into()))?
                    .clone(),
            );
        }
        "--entry" => {
            let value = iter
                .next()
                .ok_or(UsageError::Message("--entry requires a value".into()))?;
            parsed.entry = Some(value.parse().map_err(|_| {
                UsageError::Message("--entry must be an integer queue entry id".into())
            })?);
        }
        "--since-revision" => {
            parsed.status_revision = Some(
                iter.next()
                    .ok_or(UsageError::Message(
                        "--since-revision requires a value".into(),
                    ))?
                    .clone(),
            );
        }
        "--since" => {
            let value = iter
                .next()
                .ok_or(UsageError::Message("--since requires a value".into()))?;
            parsed.since =
                Some(value.parse().map_err(|_| {
                    UsageError::Message("--since must be an integer event id".into())
                })?);
        }
        "--before" => {
            let value = iter
                .next()
                .ok_or(UsageError::Message("--before requires a value".into()))?;
            parsed.before = Some(value.parse().map_err(|_| {
                UsageError::Message("--before must be an integer operation id".into())
            })?);
        }
        _ => return Ok(false),
    }
    Ok(true)
}
