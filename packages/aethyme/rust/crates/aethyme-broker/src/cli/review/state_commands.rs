//! Recording a review's state and waiving one.

use super::*;

pub(in super::super) fn run_review_state(parsed: Parsed) -> Result<(), UsageError> {
    let repository = parsed.repository.clone().ok_or_else(|| {
        UsageError::Message(
            "review state requires --repo <owner/name> --pr <number> --type <review-type> --state <state>"
                .into(),
        )
    })?;
    let pull_request = parsed
        .pr_number
        .ok_or_else(|| UsageError::Message("review state requires --pr <number>".into()))?;
    let review_type = parsed
        .review_type
        .clone()
        .ok_or_else(|| UsageError::Message("review state requires --type <review-type>".into()))?;
    let label = parsed
        .review_state
        .clone()
        .ok_or_else(|| UsageError::Message("review state requires --state <state>".into()))?;
    let state = crate::ReviewRequestState::parse(&label).ok_or_else(|| {
        UsageError::Message(format!(
            "unknown review state {label:?}; expected requested, running, satisfied, failed, recorded, or abandoned"
        ))
    })?;
    // `waived` is reachable through `review waive` and nowhere else. This
    // command takes no reason and no author, so accepting the label here would
    // reintroduce the unattributed override in the very place that is supposed
    // to have stopped being one.
    if state == crate::ReviewRequestState::Waived {
        return Err(UsageError::Message(
            "`review state --state waived` is not a thing; use `aethyme broker advanced review waive \
             --repo <owner/name> --pr <number> --type <review-type> --head <sha> --reason <text>`, \
             which records who waived it and why"
                .into(),
        ));
    }

    let has_completion_argument = parsed.verdict.is_some()
        || parsed.completed_for_commit.is_some()
        || parsed.reviewer_provider.is_some()
        || parsed.reviewer_model.is_some();
    let completion = if state == crate::ReviewRequestState::Satisfied {
        let verdict_label = parsed.verdict.as_deref().ok_or_else(|| {
            UsageError::Message(
                "review state --state satisfied requires --verdict <pass|fail|changes_requested|commented>"
                    .into(),
            )
        })?;
        let verdict = crate::ReviewVerdict::parse(verdict_label).ok_or_else(|| {
            UsageError::Message(format!(
                "unknown review verdict {verdict_label:?}; expected pass, fail, changes_requested, or commented"
            ))
        })?;
        let completed_for_commit = parsed
            .completed_for_commit
            .clone()
            .map(|commit| commit.trim().to_string())
            .filter(|commit| !commit.is_empty())
            .ok_or_else(|| {
                UsageError::Message(
                    "review state --state satisfied requires --completed-for-commit <sha>".into(),
                )
            })?;
        let reviewer_provider = parsed
            .reviewer_provider
            .clone()
            .map(|provider| provider.trim().to_string())
            .filter(|provider| !provider.is_empty())
            .ok_or_else(|| {
                UsageError::Message(
                    "review state --state satisfied requires --reviewer-provider <provider>".into(),
                )
            })?;
        let reviewer_model = parsed
            .reviewer_model
            .clone()
            .map(|model| model.trim().to_string())
            .filter(|model| !model.is_empty());
        Some((
            completed_for_commit,
            verdict,
            reviewer_provider,
            reviewer_model,
        ))
    } else {
        if has_completion_argument {
            return Err(UsageError::Message(
                "--verdict, --completed-for-commit, and reviewer identity are only valid when --state satisfied"
                    .into(),
            ));
        }
        None
    };
    // A head that is not a commit at all is a usage error; refuse it before
    // the writable open below, whose startup maintenance a refused command
    // must not trigger. Matching it against recorded heads needs the broker.
    if let Some(prefix) = parsed.head.as_deref().filter(|prefix| prefix.len() < 40) {
        refuse_malformed_review_head(prefix)?;
    }

    let mut broker = open_broker(parsed.read_only_snapshot)?;

    // `review ledger` prints a 12-character head while this command matched on
    // the full forty, so the one value an operator has in front of them was the
    // one value this refused -- and the refusal below names `review ledger` as
    // where to look, which closed the loop. Resolving a prefix opens it.
    //
    // A prefix that resolves to nothing keeps the operator's own spelling, so
    // the "no code review is recorded" refusal below names what they typed.
    // A prefix that is not a commit at all is refused here instead: it is a
    // usage error, and reporting it as an absent review would be this command's
    // original defect wearing the other face.
    let head = match parsed.head.as_deref() {
        Some(prefix) if prefix.len() < 40 => {
            let recorded: Vec<String> = broker
                .store()
                .review_requests_for_pr(&repository, pull_request)
                .map_err(to_usage)?
                .into_iter()
                .filter(|row| row.review_type == review_type)
                .map(|row| row.head_commit)
                .collect();
            match crate::review::resolve_review_head_prefix(
                recorded.iter().map(String::as_str),
                prefix,
            ) {
                Ok(Some(head)) => Some(head),
                Ok(None) => Some(prefix.to_string()),
                Err(crate::review::HeadPrefixError::Malformed(message)) => {
                    return Err(UsageError::Message(message));
                }
                Err(crate::review::HeadPrefixError::Ambiguous(candidates)) => {
                    return Err(UsageError::Message(format!(
                        "head {prefix:?} matches {} recorded {review_type} commits on \
                         {repository}#{pull_request} ({}); name the full commit",
                        candidates.len(),
                        candidates.join(", ")
                    )));
                }
            }
        }
        other => other.map(str::to_string),
    };

    // A completion without --head is unambiguous only when its completion
    // commit already identifies a row. If it names a different commit from
    // the latest request, attach it as unsolicited rather than silently
    // rewriting an older request; the reviewer can pass --head to report a
    // late result for that request explicitly.
    let existing_head = match (head.as_deref(), completion.as_ref()) {
        (Some(head), _) => Some(head),
        (None, Some((completed_for_commit, ..))) => Some(completed_for_commit.as_str()),
        (None, None) => None,
    };
    let existing = broker
        .store()
        .latest_review_request(&repository, pull_request, &review_type, existing_head)
        .map_err(to_usage)?;
    let updated = if let Some((completed_for_commit, verdict, reviewer_provider, reviewer_model)) =
        completion
    {
        match existing {
            Some(existing) => broker
                .store()
                .complete_review_request(
                    existing.id,
                    &completed_for_commit,
                    verdict,
                    &reviewer_provider,
                    reviewer_model.as_deref(),
                    parsed.note.as_deref(),
                    now_ms(),
                )
                .map_err(to_usage)?,
            None if parsed.head.is_none() => {
                broker
                    .store()
                    .record_unsolicited_review_completion(
                        &repository,
                        pull_request,
                        &review_type,
                        &completed_for_commit,
                        verdict,
                        &reviewer_provider,
                        reviewer_model.as_deref(),
                        parsed.note.as_deref(),
                        now_ms(),
                    )
                    .map_err(to_usage)?
                    .0
            }
            None => {
                return Err(UsageError::Message(format!(
                    "no {review_type} review is recorded for {repository}#{pull_request}{}; `aethyme broker advanced review ledger --repo {repository} --pr {pull_request}` lists what is, and omit --head only for an unsolicited completion",
                    match parsed.head.as_deref() {
                        Some(head) => format!(" at {head}"),
                        None => String::new(),
                    }
                )));
            }
        }
    } else {
        let existing = existing.ok_or_else(|| {
            UsageError::Message(format!(
                "no {review_type} review is recorded for {repository}#{pull_request}{}; `aethyme broker advanced review ledger --repo {repository} --pr {pull_request}` lists what is",
                match parsed.head.as_deref() {
                    Some(head) => format!(" at {head}"),
                    None => String::new(),
                }
            ))
        })?;
        broker
            .store()
            .set_review_request_state(existing.id, state, parsed.note.as_deref(), now_ms())
            .map_err(to_usage)?
    };

    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&updated)?);
    } else {
        out!(
            "{} review on {}#{} at {} is now {}.",
            updated.review_type,
            updated.repository,
            updated.pr_number,
            &updated.head_commit[..12.min(updated.head_commit.len())],
            updated.state.label()
        );
    }
    Ok(())
}

/// Excuse one dimension at one head, with an author and a reason.
///
/// Repository-scoped rather than session-scoped, like `ledger` and `state`: a
/// waiver is a statement about a pull request, and binding it to a session
/// would make it expire with a worktree instead of with a commit.
pub(in super::super) fn run_review_waive(parsed: Parsed) -> Result<(), UsageError> {
    let repository = parsed.repository.clone().ok_or_else(|| {
        UsageError::Message(
            "review waive requires --repo <owner/name> --pr <number> --type <review-type> --head <sha> --reason <text>"
                .into(),
        )
    })?;
    let pull_request = parsed
        .pr_number
        .ok_or_else(|| UsageError::Message("review waive requires --pr <number>".into()))?;
    let review_type = parsed
        .review_type
        .clone()
        .ok_or_else(|| UsageError::Message("review waive requires --type <review-type>".into()))?;
    // Required, unlike `review state`, and deliberately not defaulted to the
    // pull request's current head. The head *is* the waiver's scope, so a
    // default would have the operator excuse a dimension at a commit they never
    // named -- and for the dimension most worth waiving, the one no review was
    // ever requested for, there is no latest request to default to.
    let head_argument = parsed.head.clone().ok_or_else(|| {
        UsageError::Message(
            "review waive requires --head <sha>: a waiver applies to one commit, and \
             defaulting it would excuse a dimension at a commit nobody named"
                .into(),
        )
    })?;
    // Text, not a digest. Every other `--reason` in this CLI authorizes a
    // coordinated operation and is retained only as a SHA-256 so the
    // authorization can be proven without being kept; this one is the
    // explanation a reviewer reads months later, and a digest tells them
    // nothing.
    let reason = parsed
        .reason
        .clone()
        .map(|reason| reason.trim().to_string())
        .filter(|reason| !reason.is_empty())
        .ok_or_else(|| {
            UsageError::Message(
                "review waive requires --reason <text>: a waiver with no reason is the \
                 unexplained override this command exists to replace"
                    .into(),
            )
        })?;
    // As in `review state`: a head that is not a commit at all is refused
    // before the writable open, whose startup maintenance it must not trigger.
    if head_argument.len() < 40 {
        refuse_malformed_review_head(&head_argument)?;
    }

    let mut broker = open_broker(parsed.read_only_snapshot)?;

    // Resolved against every recorded head on this pull request, not just this
    // dimension's: the dimension being waived is frequently the one with no row
    // at all, so filtering by type would refuse the prefix exactly when the
    // operator most needs it.
    let head = if head_argument.len() < 40 {
        let recorded: Vec<String> = broker
            .store()
            .review_requests_for_pr(&repository, pull_request)
            .map_err(to_usage)?
            .into_iter()
            .map(|row| row.head_commit)
            .collect();
        match crate::review::resolve_review_head_prefix(
            recorded.iter().map(String::as_str),
            &head_argument,
        ) {
            Ok(Some(head)) => head,
            // Nothing recorded matches, which is ordinary here -- a dimension
            // nobody ever requested leaves no head to match against. Refusing
            // is still right: an abbreviation cannot be expanded from nothing,
            // and waiving a commit this command guessed at would be worse.
            Ok(None) => {
                return Err(UsageError::Message(format!(
                    "head {head_argument:?} matches no commit recorded for \
                     {repository}#{pull_request}; give the full 40-character commit"
                )));
            }
            Err(crate::review::HeadPrefixError::Malformed(message)) => {
                return Err(UsageError::Message(message));
            }
            Err(crate::review::HeadPrefixError::Ambiguous(candidates)) => {
                return Err(UsageError::Message(format!(
                    "head {head_argument:?} matches {} recorded commits on \
                     {repository}#{pull_request} ({}); name the full commit",
                    candidates.len(),
                    candidates.join(", ")
                )));
            }
        }
    } else {
        head_argument
    };

    // A satisfied row is the one thing a waiver must never overwrite. The row
    // records that a review happened; replacing it with "excused" destroys the
    // only evidence that it did, and the operator asking for this has almost
    // certainly named the wrong dimension -- a satisfied review is not blocking
    // anything.
    if let Some(existing) = broker
        .store()
        .latest_review_request(&repository, pull_request, &review_type, Some(&head))
        .map_err(to_usage)?
        && existing.state == crate::ReviewRequestState::Satisfied
    {
        return Err(UsageError::Message(format!(
            "the {review_type} review on {repository}#{pull_request} at {} is already \
             satisfied; waiving it would replace a recorded verdict with an excuse",
            &head[..12.min(head.len())]
        )));
    }

    let waiver = crate::ReviewWaiver::new(
        session_agent_identity(parsed.agent.as_deref()).as_deref(),
        &reason,
    );
    let waived = broker
        .store()
        .waive_review_request(
            &repository,
            pull_request,
            &review_type,
            &head,
            &waiver.detail(),
            now_ms(),
        )
        .map_err(to_usage)?;

    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&waived)?);
    } else {
        out!(
            "{} review on {}#{} at {} is waived by {}: {}",
            waived.review_type,
            waived.repository,
            waived.pr_number,
            &waived.head_commit[..12.min(waived.head_commit.len())],
            waiver.who,
            waiver.reason
        );
        out!("Only this dimension, only this head. A new head is unwaived.");
    }
    Ok(())
}
