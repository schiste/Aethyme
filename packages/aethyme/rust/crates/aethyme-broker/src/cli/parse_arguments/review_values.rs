//! Flags of reviews, issue reports and revisions.

use super::*;

pub(super) fn review_value(
    parsed: &mut Parsed,
    arg: &str,
    iter: &mut std::slice::Iter<'_, String>,
) -> Result<bool, UsageError> {
    match arg {
        "--type" => {
            parsed.review_type = Some(
                iter.next()
                    .ok_or(UsageError::Message("--type requires a review type".into()))?
                    .clone(),
            )
        }
        "--state" => {
            parsed.review_state = Some(
                iter.next()
                    .ok_or(UsageError::Message("--state requires a state".into()))?
                    .clone(),
            )
        }
        "--note" => {
            parsed.note = Some(
                iter.next()
                    .ok_or(UsageError::Message("--note requires text".into()))?
                    .clone(),
            )
        }
        "--verdict" => {
            parsed.verdict = Some(
                iter.next()
                    .ok_or(UsageError::Message("--verdict requires a value".into()))?
                    .clone(),
            )
        }
        "--completed-for-commit" => {
            parsed.completed_for_commit = Some(
                iter.next()
                    .ok_or(UsageError::Message(
                        "--completed-for-commit requires a commit".into(),
                    ))?
                    .clone(),
            )
        }
        "--reviewer-provider" => {
            parsed.reviewer_provider = Some(
                iter.next()
                    .ok_or(UsageError::Message(
                        "--reviewer-provider requires a provider".into(),
                    ))?
                    .clone(),
            )
        }
        "--reviewer-model" => {
            parsed.reviewer_model = Some(
                iter.next()
                    .ok_or(UsageError::Message(
                        "--reviewer-model requires a model".into(),
                    ))?
                    .clone(),
            )
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub(super) fn issue_value(
    parsed: &mut Parsed,
    arg: &str,
    iter: &mut std::slice::Iter<'_, String>,
) -> Result<bool, UsageError> {
    match arg {
        "--title" => {
            parsed.title = Some(
                iter.next()
                    .ok_or(UsageError::Message("--title requires a value".into()))?
                    .clone(),
            )
        }
        "--fingerprint" => {
            parsed.fingerprint = Some(
                iter.next()
                    .ok_or(UsageError::Message("--fingerprint requires a value".into()))?
                    .clone(),
            )
        }
        "--body-file" => {
            parsed.body_file = Some(PathBuf::from(
                iter.next()
                    .ok_or(UsageError::Message("--body-file requires a path".into()))?
                    .clone(),
            ))
        }
        "--label" => parsed.labels.push(
            iter.next()
                .ok_or(UsageError::Message("--label requires a value".into()))?
                .clone(),
        ),
        "--source" => {
            parsed.outcome_source = Some(
                iter.next()
                    .ok_or(UsageError::Message(
                        "--source requires <kind>:<name>".into(),
                    ))?
                    .clone(),
            )
        }
        "--key" => {
            parsed.outcome_key = Some(
                iter.next()
                    .ok_or(UsageError::Message("--key requires a value".into()))?
                    .clone(),
            )
        }
        "--commits" => {
            parsed.commits = Some(
                iter.next()
                    .ok_or(UsageError::Message(
                        "--commits requires a range such as <from>..<to>".into(),
                    ))?
                    .clone(),
            )
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub(super) fn revision_value(
    parsed: &mut Parsed,
    arg: &str,
    iter: &mut std::slice::Iter<'_, String>,
) -> Result<bool, UsageError> {
    match arg {
        "--upstream" => {
            parsed.upstream = Some(
                iter.next()
                    .ok_or(UsageError::Message("--upstream requires a ref".into()))?
                    .clone(),
            )
        }
        "--base" => {
            parsed.base = Some(
                iter.next()
                    .ok_or(UsageError::Message("--base requires a ref".into()))?
                    .clone(),
            )
        }
        "--head" => {
            parsed.head = Some(
                iter.next()
                    .ok_or(UsageError::Message("--head requires a ref".into()))?
                    .clone(),
            )
        }
        "--lane" => {
            parsed.lane = Some(
                iter.next()
                    .ok_or(UsageError::Message("--lane requires a lane".into()))?
                    .clone(),
            )
        }
        "--resolution-file" => {
            parsed.resolution_file = Some(PathBuf::from(
                iter.next()
                    .ok_or(UsageError::Message(
                        "--resolution-file requires a path".into(),
                    ))?
                    .clone(),
            ))
        }
        "--write-resolution-template" => {
            parsed.write_resolution_template = Some(PathBuf::from(iter.next().ok_or(
                UsageError::Message("--write-resolution-template requires a path".into()),
            )?))
        }
        "--worktree" => {
            parsed.worktree = Some(PathBuf::from(
                iter.next()
                    .ok_or(UsageError::Message("--worktree requires a path".into()))?
                    .clone(),
            ))
        }
        "--tabs-file" => {
            parsed.tabs_file = Some(PathBuf::from(
                iter.next()
                    .ok_or(UsageError::Message("--tabs-file requires a path".into()))?
                    .clone(),
            ));
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub(super) fn file_value(
    parsed: &mut Parsed,
    arg: &str,
    iter: &mut std::slice::Iter<'_, String>,
) -> Result<bool, UsageError> {
    match arg {
        "--output" => {
            parsed.output = Some(PathBuf::from(
                iter.next()
                    .ok_or(UsageError::Message("--output requires a path".into()))?
                    .clone(),
            ))
        }
        "--form" => {
            parsed.form = Some(PathBuf::from(
                iter.next()
                    .ok_or(UsageError::Message("--form requires a path".into()))?
                    .clone(),
            ))
        }
        "--broker-bin" => {
            parsed.broker_bin = Some(PathBuf::from(iter.next().ok_or_else(|| {
                UsageError::Message("--broker-bin requires an absolute router path".into())
            })?));
        }
        "--grant-out" => {
            parsed.grant_out = Some(PathBuf::from(
                iter.next()
                    .ok_or(UsageError::Message("--grant-out requires a path".into()))?,
            ))
        }
        "--cleanup-command" => {
            parsed.cleanup_command = Some(
                iter.next()
                    .ok_or(UsageError::Message(
                        "--cleanup-command requires a shell command".into(),
                    ))?
                    .clone(),
            )
        }
        "--only" => {
            parsed.only = Some(
                iter.next()
                    .ok_or(UsageError::Message("--only requires a gate name".into()))?
                    .clone(),
            )
        }
        "--require" => {
            parsed.required_mode = Some(
                iter.next()
                    .ok_or(UsageError::Message(
                        "--require requires a readiness level".into(),
                    ))?
                    .clone(),
            )
        }
        _ => return Ok(false),
    }
    Ok(true)
}
