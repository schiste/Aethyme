//! `broker review`: routing, running and recording reviews.

use super::*;

const REVIEW_THREAD_REPLY_USAGE: &str = "usage: aethyme broker advanced review-thread reply <thread-id> --session <id> --repo <owner/name> --pr <number> --message <text> --reason <text> [--no-wait|--queue-timeout <seconds>] [--json]";
const REVIEW_THREAD_RESOLVE_USAGE: &str = "usage: aethyme broker advanced review-thread resolve <thread-id> --session <id> --repo <owner/name> --pr <number> --reason <text> [--no-wait|--queue-timeout <seconds>] [--json]";

/// Construct only the GraphQL fields used by the two allowlisted mutations.
fn review_thread_gh_args(query: &str, thread_id: &str, body: Option<&str>) -> Vec<String> {
    let mut args = vec![
        "api".to_string(),
        "--method".to_string(),
        "POST".to_string(),
        "graphql".to_string(),
        "-f".to_string(),
        format!("query={query}"),
        "-f".to_string(),
        format!("threadId={thread_id}"),
    ];
    if let Some(body) = body {
        args.extend(["-f".to_string(), format!("body={body}")]);
    }
    args
}

fn review_thread_matches_target(
    response: &serde_json::Value,
    thread_id: &str,
    repository: &str,
    pull_request: i64,
) -> bool {
    let Some(node) = response.pointer("/data/node") else {
        return false;
    };
    let Some(actual_repository) = node
        .pointer("/pullRequest/repository/nameWithOwner")
        .and_then(serde_json::Value::as_str)
    else {
        return false;
    };
    node.get("id").and_then(serde_json::Value::as_str) == Some(thread_id)
        && node
            .pointer("/pullRequest/number")
            .and_then(serde_json::Value::as_i64)
            == Some(pull_request)
        && actual_repository.eq_ignore_ascii_case(repository)
}

fn validate_review_thread_target(
    parsed: &Parsed,
    thread_id: &str,
    repository: &str,
    pull_request: i64,
    queue_wait: crate::QueueWait,
) -> Result<(), UsageError> {
    let session_id = parsed.session.expect("validated review-thread session");
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let report = broker
        .run_coordinated_operation_with_wait(
            crate::CoordinatedCommand {
                session_id,
                provider: crate::OperationProvider::Github,
                repository: Some(repository.to_string()),
                resolved_target: None,
                scope: None,
                declared_effect: None,
                destructive_confirmed: false,
                cross_session: None,
                ref_write_acknowledged: false,
                authorization_reason: None,
                args: review_thread_gh_args(
                    crate::gh_ref_guard::REVIEW_THREAD_LOOKUP_QUERY,
                    thread_id,
                    None,
                ),
            },
            queue_wait,
        )
        .map_err(to_usage)?;
    if !report.command_success || report.stdout_truncated || report.stderr_truncated {
        return Err(UsageError::Message(format!(
            "could not verify review thread {thread_id:?} against {repository}#{pull_request}: {}{}",
            report.stderr,
            if report.stderr_truncated {
                " [stderr truncated]"
            } else {
                ""
            }
        )));
    }
    let response: serde_json::Value = serde_json::from_str(&report.stdout).map_err(|error| {
        UsageError::Message(format!(
            "could not parse the review-thread target response: {error}"
        ))
    })?;
    if !review_thread_matches_target(&response, thread_id, repository, pull_request) {
        return Err(UsageError::Exit {
            message: format!(
                "refusing to mutate review thread {thread_id:?}: it does not belong to {repository}#{pull_request}"
            ),
            code: crate::exit_status::REFUSED,
        });
    }
    Ok(())
}

/// Reply to or resolve one exact GitHub review thread through the normal
/// coordinated GitHub write lane. `gh_ref_guard` accepts only these two query
/// shapes, and the operation lock is derived from the thread node ID.
pub(super) fn run_review_thread(mut parsed: Parsed) -> Result<(), UsageError> {
    let [action, thread_id] = parsed.positional.as_slice() else {
        return Err(UsageError::Message(format!(
            "review-thread needs `reply <thread-id>` or `resolve <thread-id>`\n{REVIEW_THREAD_REPLY_USAGE}\n{REVIEW_THREAD_RESOLVE_USAGE}"
        )));
    };
    if !crate::gh_ref_guard::is_review_thread_node_id(thread_id) {
        return Err(UsageError::Message(format!(
            "review-thread ID must be a non-empty GitHub node ID\n{}",
            if action == "resolve" {
                REVIEW_THREAD_RESOLVE_USAGE
            } else {
                REVIEW_THREAD_REPLY_USAGE
            }
        )));
    }
    let (query, body) = match action.as_str() {
        "reply" => {
            let body = parsed.message.as_deref().ok_or_else(|| {
                UsageError::Message(format!(
                    "review-thread reply requires --message\n{REVIEW_THREAD_REPLY_USAGE}"
                ))
            })?;
            if body.trim().is_empty() {
                return Err(UsageError::Message(format!(
                    "review-thread reply requires a non-empty --message\n{REVIEW_THREAD_REPLY_USAGE}"
                )));
            }
            (crate::gh_ref_guard::REVIEW_THREAD_REPLY_QUERY, Some(body))
        }
        "resolve" => {
            if parsed.message.is_some() {
                return Err(UsageError::Message(format!(
                    "review-thread resolve does not accept --message\n{REVIEW_THREAD_RESOLVE_USAGE}"
                )));
            }
            (crate::gh_ref_guard::REVIEW_THREAD_RESOLVE_QUERY, None)
        }
        _ => {
            return Err(UsageError::Message(format!(
                "unknown review-thread action {action:?}; use `reply` or `resolve`\n{REVIEW_THREAD_REPLY_USAGE}\n{REVIEW_THREAD_RESOLVE_USAGE}"
            )));
        }
    };
    if parsed.session.is_none() || parsed.repository.is_none() || parsed.reason.is_none() {
        return Err(UsageError::Message(format!(
            "review-thread writes require --session, --repo, and --reason\n{}",
            if action == "resolve" {
                REVIEW_THREAD_RESOLVE_USAGE
            } else {
                REVIEW_THREAD_REPLY_USAGE
            }
        )));
    }
    let Some(pull_request) = parsed.pr_number.filter(|number| *number > 0) else {
        return Err(UsageError::Message(format!(
            "review-thread writes require a positive --pr number\n{}",
            if action == "resolve" {
                REVIEW_THREAD_RESOLVE_USAGE
            } else {
                REVIEW_THREAD_REPLY_USAGE
            }
        )));
    };
    let repository = parsed.repository.as_deref().expect("validated repository");
    let queue_wait = match (parsed.no_wait, parsed.queue_timeout_seconds) {
        (true, Some(_)) => {
            return Err(UsageError::Message(
                "--no-wait and --queue-timeout are mutually exclusive".into(),
            ));
        }
        (true, None) => crate::QueueWait::Refuse,
        (false, Some(seconds)) => crate::QueueWait::Seconds(seconds),
        (false, None) => crate::QueueWait::Forever,
    };
    validate_review_thread_target(&parsed, thread_id, repository, pull_request, queue_wait)?;
    parsed.exec_command = review_thread_gh_args(query, thread_id, body);
    run_git_gh(parsed, "gh")
}

/// `broker review plan` -- evaluate the review policies against a change and
/// print what they would do.
///
/// A dry run with no exceptions: it reads git, reads `.aethyme/config.toml`,
/// and writes nothing. Every mutation it would make is printed as the exact
/// `aethyme broker advanced gh` command that would make it, so an operator can read the
/// decision and run it themselves before ever switching the policy on.
///
/// It deliberately does not consult the provider. Review *spend* and live
/// Chau7 tabs are the two inputs it cannot get without a network, and the plan
/// says so rather than guessing: what it shows is the decision for a pull
/// request with no reviews spent yet, which is the case an operator is trying
/// to reason about when they are writing the rules.
pub(super) fn run_review_plan(parsed: Parsed) -> Result<(), UsageError> {
    let broker = open_broker(true)?;
    // Policy is repository-level and lives in the main checkout; the change
    // being planned is in whatever worktree the caller is standing in. Reading
    // both from the main root would plan the main branch against itself, which
    // is an empty diff and an answer that looks perfectly correct.
    let root = broker.main_root().to_path_buf();
    let change_root = std::env::current_dir().map_err(|error| {
        UsageError::Message(format!("cannot read the working directory: {error}"))
    })?;
    let base = parsed
        .base
        .clone()
        .unwrap_or_else(|| "aethyme/integration".to_string());
    let pull_request = parsed.pr_number.unwrap_or(0);
    // `review plan` is an offline preview and `--repo` is optional on it, but
    // the reviewer prompt it shows is the real one -- and the real one names
    // the repository in every posting command. A placeholder is the honest
    // answer: filling in a guess from the remote would print a plan that
    // differs from the prompt `review run` will actually send.
    let repository = parsed
        .repository
        .clone()
        .unwrap_or_else(|| "<owner/name>".to_string());

    let paths = git_lines(
        &change_root,
        &["diff", "--name-only", &format!("{base}...HEAD")],
    )?;
    let messages = git_output(
        &change_root,
        &["log", "--format=%B%x00", &format!("{base}..HEAD")],
    )?;
    let classification = crate::CommitClassification::merge(
        messages
            .split('\0')
            .filter(|m| !m.trim().is_empty())
            .map(crate::parse_classification),
    );

    let trigger = crate::ReviewTriggerPolicy::load(&root).map_err(to_usage)?;
    let routing = crate::ReviewRoutingPolicy::load(&root).map_err(to_usage)?;
    let reporting = crate::ReviewReportingPolicy::load(&root).map_err(to_usage)?;
    let mut projection_policy = crate::PrProjectionPolicy::load(&root).map_err(to_usage)?;
    let classification_policy = crate::ChangeClassificationPolicy::load(&root).map_err(to_usage)?;
    projection_policy.reserve_boundary_exemptions(classification_policy.boundaries.as_ref());

    // `review plan` is the offline preview: git and config, no provider call,
    // runnable while other sessions work. It therefore cannot know which
    // lifecycle transition this is, and says so in `assumptions` rather than
    // presenting a guess as a reading. `review run` derives all of this for
    // real.
    let mut facts = crate::ChangeFacts {
        trigger: Some(crate::ReviewTrigger::PullRequestOpened),
        paths: paths.clone(),
        authored_by_model: classification.model.clone(),
        classification: classification.clone(),
        from_fork: false,
        first_time_contributor: false,
        change: None,
    };
    // Offline: fork and first-time status are assumptions here, not
    // readings, so the plan reports them unknown and never shows a waiver
    // that `review run` would only write after reading them.
    let change = classify_local_change(
        &change_root,
        &root,
        &base,
        &facts,
        false,
        &classification_policy,
        // Offline: the plan assumes the pull request carries no labels.
        &[],
    )?;
    facts.change = Some(change.clone());
    let eligible = crate::eligible_types(&trigger, &facts);
    let rule_actions = crate::rule_actions(&trigger, &facts, &eligible);
    let head = git_output(&change_root, &["rev-parse", "HEAD"])?
        .trim()
        .to_string();
    let decisions = crate::schedule(
        &trigger,
        &eligible,
        &std::collections::BTreeMap::new(),
        &head,
        // Freshness invalidates a review that was already requested, and the
        // empty spend above says none was. Resolving a base here would change
        // no decision; `review run` derives it for real.
        None,
        now_ms(),
    );

    let dispatch: Vec<crate::ReviewDispatchAction> = decisions
        .iter()
        .filter_map(|decision| match decision {
            crate::ReviewTriggerDecision::Request { review_type, .. } => {
                Some(crate::dispatch_review(
                    &routing,
                    &reporting,
                    &root,
                    &repository,
                    review_type,
                    pull_request,
                    &head,
                    &[],
                    &[],
                    // A projection has no ledger to read, so it plans the
                    // first-attempt route. Consistent with the `&[]` tabs and
                    // slots above, and with the comment at the top of this
                    // function: `review run` derives all of this for real.
                    None,
                ))
            }
            _ => None,
        })
        .collect();

    let reviews: Vec<crate::ProjectedReview> = decisions
        .iter()
        .map(|decision| crate::ProjectedReview {
            review_type: decision.review_type().to_string(),
            state: match decision {
                crate::ReviewTriggerDecision::Request { .. } => {
                    crate::ProjectedReviewState::Requested
                }
                crate::ReviewTriggerDecision::Defer { .. } => crate::ProjectedReviewState::Deferred,
                crate::ReviewTriggerDecision::Skip { .. } => crate::ProjectedReviewState::Skipped,
            },
            detail: None,
        })
        .collect();
    let mut reviews = reviews;
    reviews.extend(auto_waived_reviews(&rule_actions));
    let projection = crate::ReviewProjection {
        head: Some(head.clone()),
        reviews,
        classification: classification.clone(),
        conflicts: Vec::new(),
        quality_report: None,
        change: Some(change.clone()),
        rule_labels: rule_labels(&rule_actions),
    };
    let assumed_pr = crate::PrProjectionFacts {
        pull_request,
        // Offline: the plan assumes no rule comment exists yet, as it assumes
        // no Aethyme comment and no labels (see `assumptions`).
        rule_comments: Some(std::collections::BTreeMap::new()),
        ..Default::default()
    };
    let projection_actions = crate::project(&projection_policy, &projection, &assumed_pr);
    let rule_comments = plan_rule_comments_for(
        &trigger,
        &projection_policy,
        &facts,
        true,
        &assumed_pr,
        &crate::RuleCommentContext {
            pull_request,
            head: head.clone(),
            base: base.clone(),
        },
    );

    let report = serde_json::json!({
        "policy_root": root.display().to_string(),
        "change_root": change_root.display().to_string(),
        "base": base,
        "head": head,
        "pull_request": pull_request,
        "changed_paths": paths.len(),
        "classification": classification,
        "change": change,
        "rule_actions": rule_actions,
        "trigger_enabled": trigger.enabled,
        "routing_enabled": routing.enabled,
        "projection_enabled": projection_policy.enabled,
        "eligible": eligible,
        "decisions": decisions,
        "dispatch": dispatch,
        "projection": projection_actions,
        "rule_comments": rule_comments.decisions,
        "assumptions": [
            "no reviews have been spent on this pull request yet",
            "no Chau7 tabs and no reviews are in flight",
            "the pull request carries no labels and no Aethyme comment",
            "the change is a newly opened pull request, by a known contributor, \
             not from a fork",
        ],
        "performed": false,
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| UsageError::Message(e.to_string()))?
    );
    Ok(())
}

/// Read what the provider says about a pull request right now, read-only.
///
/// `None` means the question could not be answered -- no `gh`, no auth, no such
/// pull request. Callers treat that as "no observation", which makes the tick
/// derive `PullRequestOpened` and re-ask rather than invent a transition. An
/// unnecessary review is the documented cost of an unverified signal; a
/// silently skipped one is not.
pub(super) fn read_pull_request_snapshot(
    root: &Path,
    repository: &str,
    pull_request: i64,
) -> Option<crate::ProviderPullRequest> {
    let (owner, name) = repository.split_once('/')?;
    let query = "query AethymeReviewSnapshot($owner:String!,$repository:String!,$number:Int!) {
        repository(owner:$owner,name:$repository) {
            pullRequest(number:$number) {
                headRefOid baseRefName baseRef { name target { oid } }
                isDraft state isCrossRepository
                reviews(first:1,states:[DISMISSED]) { totalCount }
            }
        }
    }";
    let output = std::process::Command::new("gh")
        .current_dir(root)
        .args([
            "api",
            "graphql",
            "-f",
            &format!("query={query}"),
            "-f",
            &format!("owner={owner}"),
            "-f",
            &format!("repository={name}"),
            "-F",
            &format!("number={pull_request}"),
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    if response.get("errors").is_some() {
        return None;
    }
    let json = &response["data"]["repository"]["pullRequest"];
    let head_commit = json["headRefOid"].as_str()?;
    let base_ref = json["baseRefName"].as_str()?;
    let base_commit = json["baseRef"]["target"]["oid"]
        .as_str()
        .filter(|oid| {
            json["baseRef"]["name"].as_str() == Some(base_ref)
                && matches!(oid.len(), 40 | 64)
                && oid
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
        .map(String::from);
    // Dismissal is an event, and a snapshot can only show it as a count that
    // grew since the last look.
    let dismissed_reviews = json["reviews"]["totalCount"].as_i64()?;
    Some(crate::ProviderPullRequest {
        head_commit: head_commit.into(),
        base_ref: base_ref.into(),
        base_commit,
        is_draft: json["isDraft"].as_bool().unwrap_or(false),
        state: json["state"]
            .as_str()
            .unwrap_or("open")
            .to_ascii_lowercase(),
        from_fork: json["isCrossRepository"].as_bool().unwrap_or(false),
        dismissed_reviews,
        author_association: read_author_association(root, repository, pull_request),
    })
}

/// The author's relationship to the repository, from the provider.
///
/// A separate call because `gh pr view --json` does not expose
/// `authorAssociation`; the REST representation does. Read-only, and a failure
/// answers `None`, which [`crate::first_time_contributor`] treats as "not new"
/// rather than as "new".
pub(super) fn read_author_association(
    root: &Path,
    repository: &str,
    pull_request: i64,
) -> Option<String> {
    let output = std::process::Command::new("gh")
        .current_dir(root)
        .args([
            "api",
            &format!("repos/{repository}/pulls/{pull_request}"),
            "--jq",
            ".author_association",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if value.is_empty() || value == "null" {
        return None;
    }
    Some(value.to_ascii_lowercase())
}

/// The change itself -- paths, declarations, head -- from the provider.
///
/// `review run` normally describes the working directory it was invoked in,
/// which is right for an agent reviewing its own branch and impossible for a
/// sweep: a tick visits every open pull request and is standing in none of
/// them. Asking the provider needs no fetch, no checkout, and no local ref, so
/// one tick can route a repository it has never cloned.
/// One pull request's change, as the provider describes it.
pub(super) struct ProviderChange {
    pub(super) paths: Vec<String>,
    pub(super) classification: crate::CommitClassification,
    pub(super) head: String,
    /// Per-file line counts, which the change classification measures (#584).
    pub(super) files: Vec<crate::ChangedFile>,
    /// Whether `files` is the whole change (`changedFiles` matches).
    pub(super) files_complete: bool,
    /// The provider diff base, whose `.gitattributes` decides generated files.
    /// Review freshness uses the live target from the independent snapshot.
    pub(super) base_commit: Option<String>,
}

pub(super) fn read_change_from_provider(
    root: &Path,
    repository: &str,
    pull_request: i64,
) -> Option<ProviderChange> {
    let output = std::process::Command::new("gh")
        .current_dir(root)
        .args([
            "pr",
            "view",
            &pull_request.to_string(),
            "--repo",
            repository,
            "--json",
            "files,commits,headRefOid,baseRefOid,changedFiles",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    let paths = json["files"]
        .as_array()
        .map(|files| {
            files
                .iter()
                .filter_map(|file| file["path"].as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    // Trailers live in the body, and `merge` is oldest-first, so the order the
    // provider returns commits in is the order declarations must be read in.
    let classification = crate::CommitClassification::merge(
        json["commits"]
            .as_array()
            .map(|commits| {
                commits
                    .iter()
                    .map(|commit| {
                        let headline = commit["messageHeadline"].as_str().unwrap_or_default();
                        let body = commit["messageBody"].as_str().unwrap_or_default();
                        crate::parse_classification(&format!("{headline}\n{body}"))
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
    );
    let head = json["headRefOid"].as_str()?.to_string();
    // The same `files` array carries per-file line counts, which is what the
    // change classification measures (#584).
    let files: Vec<crate::ChangedFile> = json["files"]
        .as_array()
        .map(|files| {
            files
                .iter()
                .filter_map(|file| {
                    Some(crate::ChangedFile {
                        path: file["path"].as_str()?.to_string(),
                        old_path: None,
                        added: file["additions"].as_u64(),
                        deleted: file["deletions"].as_u64(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let base_commit = json["baseRefOid"].as_str().map(String::from);
    // The provider caps the file list; a list shorter than the change's own
    // count cannot clear a path-based signal.
    let files_complete = json["changedFiles"]
        .as_u64()
        .is_some_and(|count| count == files.len() as u64);
    Some(ProviderChange {
        paths,
        classification,
        head,
        files,
        files_complete,
        base_commit,
    })
}

/// Whether `head` has `previous` in its history.
///
/// This is what separates a commit added on top from a head that replaced the
/// old one, and only a repository can answer it. An unknown answer is `false`,
/// which reports `ReplacementCommit`: treating a rewrite as an append would
/// tell a rule that history it already reviewed is still intact when it may not
/// be, and that is the direction that loses a review.
pub(super) fn head_descends_from(root: &Path, previous: &str, head: &str) -> bool {
    if previous.is_empty() || head.is_empty() {
        return false;
    }
    crate::git::git_command()
        .current_dir(root)
        .args(["merge-base", "--is-ancestor", previous, head])
        .output()
        .is_ok_and(|output| output.status.success())
}

/// Everything the decision plane reads about a change, gathered for real.
///
/// The trigger and the provider-supplied facts used to be hardcoded here, which
/// meant every rule keyed on `on`, `from_fork` or `first_time_contributor`
/// parsed, loaded, and never matched. Returns the snapshot alongside the facts
/// so the caller can record the observation once the tick has acted on it.
/// `snapshot` is [`read_pull_request_snapshot`]'s answer, read by the caller
/// alongside its other provider reads.
pub(super) fn gather_change_facts(
    store_root: &Path,
    snapshot: Option<crate::ProviderPullRequest>,
    paths: Vec<String>,
    classification: crate::CommitClassification,
    previous: Option<&crate::PullRequestObservation>,
) -> (crate::ChangeFacts, Option<crate::ProviderPullRequest>) {
    let Some(snapshot) = snapshot else {
        return (
            crate::ChangeFacts {
                trigger: Some(crate::ReviewTrigger::PullRequestOpened),
                authored_by_model: classification.model.clone(),
                paths,
                classification,
                from_fork: false,
                first_time_contributor: false,
                change: None,
            },
            None,
        );
    };
    let descends = previous.is_some_and(|previous| {
        head_descends_from(store_root, &previous.head_commit, &snapshot.head_commit)
    });
    let facts = crate::ChangeFacts {
        trigger: Some(crate::derive_trigger(previous, &snapshot, descends)),
        paths,
        authored_by_model: classification.model.clone(),
        classification,
        from_fork: snapshot.from_fork,
        first_time_contributor: crate::first_time_contributor(
            snapshot.author_association.as_deref(),
        ),
        change: None,
    };
    (facts, Some(snapshot))
}

/// Aethyme's own comment on a pull request, from the `comments` array of
/// `gh pr view --json comments`.
///
/// The id is read from each comment's `url` and never from its `id`: `gh`
/// reports the latter as a GraphQL node id, while the endpoint that edits a
/// comment takes the REST integer. See [`crate::rest_comment_id`].
///
/// A comment whose url yields no id is skipped when it is someone else's --
/// it was never a candidate, so nothing is lost -- and is an error when it
/// carries [`crate::COMMENT_MARKER`]. That asymmetry is the whole point of
/// this function. Elsewhere in `read_pull_request_facts`, missing data means
/// the pull request really might be untouched, and planning to create is the
/// right guess. Here the pull request demonstrably is not untouched: Aethyme's
/// own comment is sitting in the payload. Reporting it absent is not a guess
/// but a known-false statement, and the write it licenses posts a second
/// comment beside the first. Refusing costs one sweep; guessing costs a comment
/// per sweep, forever, and the duplicates cannot be told apart afterwards.
pub(super) fn owned_comment_from_view(
    repository: &str,
    pull_request: i64,
    comments: &[serde_json::Value],
) -> Result<Option<crate::OwnedComment>, UsageError> {
    let mut readable: Vec<(i64, String)> = Vec::new();
    for comment in comments {
        let Some(body) = comment["body"].as_str() else {
            continue;
        };
        match comment["url"].as_str().and_then(crate::rest_comment_id) {
            Some(id) => readable.push((id, body.to_string())),
            None if body.contains(crate::COMMENT_MARKER) => {
                return Err(UsageError::Message(format!(
                    "{repository}#{pull_request} already carries an Aethyme review comment, but \
                     its REST id could not be read from its url ({}); refusing to project rather \
                     than post a second comment beside it. `gh pr view --json comments` must \
                     report a url ending in `#issuecomment-<id>`.",
                    comment["url"].as_str().unwrap_or("<no url>")
                )));
            }
            None => {}
        }
    }
    Ok(crate::find_owned_comment(
        readable.iter().map(|(id, body)| (*id, body.as_str())),
    ))
}

/// The broker's own rule comments (#596), by key, or `None` when they cannot
/// be read safely.
///
/// "Own" means written by the identity `gh` acts as. Anybody can paste a
/// marker into a comment; adopting one would let a rule edit or delete it.
/// Without that identity, or with a marked comment whose REST id is
/// unreadable, the answer is `None` and no rule comment is written.
fn rule_comments_from_view(
    viewer: Option<std::process::Output>,
    comments: &[serde_json::Value],
) -> Option<std::collections::BTreeMap<String, crate::OwnedComment>> {
    let viewer = viewer
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .filter(|login| !login.is_empty() && login != "null")?;
    let mut readable: Vec<(i64, String, String)> = Vec::new();
    for comment in comments {
        let Some(body) = comment["body"].as_str() else {
            continue;
        };
        let author = comment["author"]["login"].as_str().unwrap_or_default();
        match comment["url"].as_str().and_then(crate::rest_comment_id) {
            Some(id) => readable.push((id, author.to_string(), body.to_string())),
            None if author == viewer && crate::rule_comments::rule_comment_key(body).is_some() => {
                return None;
            }
            None => {}
        }
    }
    Some(crate::own_rule_comments(
        readable
            .iter()
            .map(|(id, author, body)| (*id, author.as_str(), body.as_str())),
        &viewer,
    ))
}

/// The first `[review.projection] reserved` label the pull request carries.
///
/// Only the human skip-review set counts: the boundary exemption labels are
/// protected from removal but must not silence rule comments.
fn carried_reserved_label(
    projection: &crate::PrProjectionPolicy,
    current_labels: &[String],
) -> Option<String> {
    projection
        .reserved
        .iter()
        .map(|suffix| format!("{}{suffix}", projection.label_prefix))
        .find(|label| current_labels.contains(label))
}

#[cfg(test)]
mod boundary_label_tests {
    use super::*;

    #[test]
    fn an_exempt_label_does_not_suppress_rule_comments_but_skip_review_does() {
        let boundaries: toml::Value = toml::from_str(
            "groups = { a = [\"a/**\"] }\nexempt_labels = [\"aethyme/boundary-exempt\"]",
        )
        .unwrap();
        let boundaries = crate::BoundaryPolicy::from_value(&boundaries).unwrap();
        let mut projection = crate::PrProjectionPolicy::default();
        projection.reserved.insert("skip-review".to_string());
        projection.reserve_boundary_exemptions(Some(&boundaries));
        let labels = vec!["aethyme/boundary-exempt".to_string()];
        assert_eq!(carried_reserved_label(&projection, &labels), None);
        let labels = vec![
            "aethyme/boundary-exempt".to_string(),
            "aethyme/skip-review".to_string(),
        ];
        assert_eq!(
            carried_reserved_label(&projection, &labels).as_deref(),
            Some("aethyme/skip-review")
        );
    }
}

/// What a pull request's rule comments should become (#596).
///
/// Suppressed for a fork's pull request unless the trigger includes forks,
/// when the fork status itself is unknown, and when the pull request carries
/// a reserved label such as `aethyme/skip-review`: a judgement parked there by
/// a human is not something a rule talks over.
fn plan_rule_comments_for(
    trigger: &crate::ReviewTriggerPolicy,
    projection: &crate::PrProjectionPolicy,
    facts: &crate::ChangeFacts,
    fork_known: bool,
    pr_facts: &crate::PrProjectionFacts,
    context: &crate::RuleCommentContext,
) -> crate::RuleCommentPlan {
    let wants = crate::rule_comment_wants(trigger, facts, context);
    let reserved = carried_reserved_label(projection, &pr_facts.current_labels);
    let suppressed = if !fork_known {
        Some("whether the pull request comes from a fork could not be read".to_string())
    } else if facts.from_fork && !trigger.include_forks {
        Some(
            "pull request is from a fork; rule comments are not posted on forks unless \
             `[review.trigger] include_forks = true`"
                .to_string(),
        )
    } else {
        reserved.map(|label| format!("the pull request carries the reserved label `{label}`"))
    };
    crate::plan_rule_comments(
        &wants,
        pr_facts.rule_comments.as_ref(),
        suppressed.as_deref(),
    )
}

/// Read the pull request facts the projection needs, with read-only `gh`.
///
/// Read-only GitHub inspection runs directly; only writes go through the
/// coordinated lane. A repository whose `gh` is unauthenticated, or a pull
/// request that does not exist, is not a hard failure here: the projection then
/// sees an empty pull request and plans to create its comment and labels, which
/// the coordinated write refuses loudly if it was wrong. Guessing quietly is
/// what this avoids.
///
/// One observation *is* a hard failure, and `owned_comment_from_view` says why.
pub(super) fn read_pull_request_facts(
    root: &Path,
    repository: &str,
    pull_request: i64,
) -> Result<crate::PrProjectionFacts, UsageError> {
    let mut facts = crate::PrProjectionFacts {
        pull_request,
        ..Default::default()
    };
    // These provider reads are independent. Start the label lookup and the
    // `gh` identity lookup first so their network latency overlaps the PR
    // view; collect all of them before planning any writes, including when
    // any provider call fails.
    let spawn_read = |args: &[&str]| {
        std::process::Command::new("gh")
            .current_dir(root)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
    };
    let labels = spawn_read(&[
        "label", "list", "--repo", repository, "--limit", "200", "--json", "name",
    ]);
    let viewer = spawn_read(&["api", "user", "--jq", ".login"]);
    let view = std::process::Command::new("gh")
        .current_dir(root)
        .args([
            "pr",
            "view",
            &pull_request.to_string(),
            "--repo",
            repository,
            "--json",
            "labels,comments",
        ])
        .output();
    let labels = labels.and_then(|child| child.wait_with_output());
    let viewer = viewer.and_then(|child| child.wait_with_output()).ok();
    if let Ok(output) = view
        && output.status.success()
        && let Ok(json) = serde_json::from_slice::<serde_json::Value>(&output.stdout)
    {
        facts.current_labels = json["labels"]
            .as_array()
            .map(|labels| {
                labels
                    .iter()
                    .filter_map(|label| label["name"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        facts.owned_comment = owned_comment_from_view(
            repository,
            pull_request,
            json["comments"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[]),
        )?;
        facts.rule_comments = rule_comments_from_view(
            viewer,
            json["comments"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[]),
        );
    }
    if let Ok(output) = labels
        && output.status.success()
        && let Ok(json) = serde_json::from_slice::<serde_json::Value>(&output.stdout)
        && let Some(array) = json.as_array()
    {
        facts.repository_labels = array
            .iter()
            .filter_map(|label| label["name"].as_str().map(String::from))
            .collect();
    }
    Ok(facts)
}

/// The read-only provider reads a review run makes, started together.
///
/// They were sequential `gh` calls, most of `review_on_push`'s 4.2 s average
/// (15 pushes, 2026-11-12), and none depends on another or on the change read.
/// Each runs on its own thread under the run's span recorder. Only `gh` runs
/// there: Git reads stay on the calling thread, whose deadline, isolation and
/// telemetry are thread-local.
struct ProviderPrefetch {
    snapshot: std::thread::JoinHandle<Option<crate::ProviderPullRequest>>,
    pr_facts: std::thread::JoinHandle<Result<crate::PrProjectionFacts, UsageError>>,
    /// Only for `--from-provider`; a local change is classified from Git.
    diff: Option<std::thread::JoinHandle<Option<Vec<String>>>>,
}

impl ProviderPrefetch {
    fn start(
        root: &Path,
        change_root: &Path,
        repository: &str,
        pull_request: i64,
        with_diff: bool,
    ) -> Self {
        fn spawn<T: Send + 'static>(
            name: &'static str,
            read: impl FnOnce() -> T + Send + 'static,
        ) -> std::thread::JoinHandle<T> {
            let recorder = crate::phase_telemetry::active();
            std::thread::spawn(move || {
                let _installed = recorder.map(crate::phase_telemetry::install);
                let _span = crate::phase_telemetry::span(name);
                read()
            })
        }
        let snapshot = {
            let (root, repository) = (root.to_path_buf(), repository.to_string());
            spawn("review_run_snapshot_read", move || {
                read_pull_request_snapshot(&root, &repository, pull_request)
            })
        };
        let pr_facts = {
            let (root, repository) = (change_root.to_path_buf(), repository.to_string());
            spawn("review_run_pr_facts_read", move || {
                read_pull_request_facts(&root, &repository, pull_request)
            })
        };
        let diff = with_diff.then(|| {
            let (root, repository) = (root.to_path_buf(), repository.to_string());
            spawn("review_run_diff_read", move || {
                read_pull_request_diff(&root, &repository, pull_request)
            })
        });
        Self {
            snapshot,
            pr_facts,
            diff,
        }
    }
}

/// One prefetched read's answer, `None` when its thread panicked. The time the
/// run still waits for it is `review_run_prefetch_wait`.
fn joined<T>(read: std::thread::JoinHandle<T>) -> Option<T> {
    let _span = crate::phase_telemetry::span("review_run_prefetch_wait");
    read.join().ok()
}

/// Perform one tick of the review router for one pull request.
///
/// This is `review plan` with the assumptions replaced by facts -- the ledger
/// for what has been spent, a Chau7 snapshot for what is in flight, and a
/// read-only `gh` for what the pull request already says -- followed by the
/// effects. `--dry-run` stops after the plan, which is what makes the first
/// run against a real repository safe to look at.
pub(super) fn run_review_run(parsed: Parsed) -> Result<serde_json::Value, UsageError> {
    // A dry run performs nothing, so it needs neither a session nor a write
    // lock -- which is what makes it runnable while other sessions are working.
    let session_id = match parsed.session {
        Some(id) => Some(id),
        None if parsed.dry_run => None,
        None => {
            return Err(UsageError::Message(
                "review run requires --session <id>".into(),
            ));
        }
    };
    let repository = parsed
        .repository
        .clone()
        .ok_or_else(|| UsageError::Message("review run requires --repo <owner/name>".into()))?;
    let pull_request = parsed
        .pr_number
        .ok_or_else(|| UsageError::Message("review run requires --pr <number>".into()))?;

    let mut broker = open_broker(parsed.dry_run)?;
    let root = broker.main_root().to_path_buf();
    let change_root = std::env::current_dir().map_err(|error| {
        UsageError::Message(format!("cannot read the working directory: {error}"))
    })?;
    let base = parsed
        .base
        .clone()
        .unwrap_or_else(|| "aethyme/integration".to_string());

    let trigger = crate::ReviewTriggerPolicy::load(&root).map_err(to_usage)?;
    let routing = crate::ReviewRoutingPolicy::load(&root).map_err(to_usage)?;
    let reporting = crate::ReviewReportingPolicy::load(&root).map_err(to_usage)?;
    let mut projection_policy = crate::PrProjectionPolicy::load(&root).map_err(to_usage)?;
    let classification_policy = crate::ChangeClassificationPolicy::load(&root).map_err(to_usage)?;
    projection_policy.reserve_boundary_exemptions(classification_policy.boundaries.as_ref());

    // The provider reads none of the steps below depend on, started now so
    // their latency overlaps the change read and the ledger work. Each is
    // joined where the run used to make it.
    let ProviderPrefetch {
        snapshot: snapshot_read,
        pr_facts: pr_facts_read,
        diff: diff_read,
    } = ProviderPrefetch::start(
        &root,
        &change_root,
        &repository,
        pull_request,
        parsed.from_provider,
    );

    // Where the change is read from. The working directory is right for an
    // agent routing its own branch and impossible for a sweep, which visits
    // every open pull request and is standing in none of them; the git reads
    // below would fail on the first one. So the source is chosen before either
    // is attempted, never after.
    let change_read = crate::phase_telemetry::span("review_run_change_read");
    let (paths, classification, head, provider_files) = if parsed.from_provider {
        let change =
            read_change_from_provider(&root, &repository, pull_request).ok_or_else(|| {
                UsageError::Message(format!(
                    "cannot read pull request {pull_request} from {repository}; \
                 --from-provider needs an authenticated gh"
                ))
            })?;
        (
            change.paths,
            change.classification,
            change.head,
            Some(((change.files, change.files_complete), change.base_commit)),
        )
    } else {
        let paths = git_lines(
            &change_root,
            &["diff", "--name-only", &format!("{base}...HEAD")],
        )?;
        let messages = git_output(
            &change_root,
            &["log", "--format=%B%x00", &format!("{base}..HEAD")],
        )?;
        let classification = crate::CommitClassification::merge(
            messages
                .split('\0')
                .filter(|m| !m.trim().is_empty())
                .map(crate::parse_classification),
        );
        let head = git_output(&change_root, &["rev-parse", "HEAD"])?
            .trim()
            .to_string();
        (paths, classification, head, None)
    };
    drop(change_read);

    // Push-triggered runs must never classify a later head as the pushed one.
    // This check also happens before expiring or creating any ledger rows.
    if let Some(expected) = parsed.head.as_deref()
        && expected != head
    {
        return Err(UsageError::Message(format!(
            "pull request {pull_request} is at {head}, not the expected head {expected}; review was not run"
        )));
    }

    // Before reading anything, stop waiting on reviews nobody is coming back
    // for. This has to happen first: an expired row becomes `abandoned`, which
    // is neither spend nor in flight, so a tick that read either before
    // expiring would plan against a repository whose slots are still held by
    // reviewers that died days ago.
    let open = broker
        .store()
        .review_requests_in_flight(&repository)
        .map_err(to_usage)?;
    let expired = crate::expired(&routing, &open, now_ms());
    if !parsed.dry_run {
        for review in &expired {
            broker
                .store()
                .set_review_request_state(
                    review.id,
                    crate::ReviewRequestState::Abandoned,
                    Some(&review.why),
                    now_ms(),
                )
                .map_err(to_usage)?;
        }
    }
    let expired_ids: std::collections::BTreeSet<i64> =
        expired.iter().map(|review| review.id).collect();

    // The three facts `review plan` has to assume. Spend is this pull request's
    // history; concurrency is the whole repository's, because `max_concurrent`
    // is a per-repository budget. Reading the slot count from this pull
    // request's rows would quietly multiply the cap by the number of open pull
    // requests, which is the opposite of what a cap is for.
    let recorded = broker
        .store()
        .review_requests_for_pr(&repository, pull_request)
        .map_err(to_usage)?;
    let spend = crate::spend_by_type(
        &recorded
            .iter()
            .filter(|row| !expired_ids.contains(&row.id))
            .cloned()
            .collect::<Vec<_>>(),
    );
    // A dry run performs nothing, so the rows it just decided to expire are
    // still open in the database. Dropping them here is what makes the plan it
    // prints the plan a real run would follow.
    let still_open: Vec<crate::ReviewRequest> = open
        .into_iter()
        .filter(|row| !expired_ids.contains(&row.id))
        .collect();
    let in_flight = crate::in_flight(&still_open);
    let tabs = read_tab_snapshot(&parsed)?;

    // Reviewer workspaces nobody is using any more. Every row this pull
    // request ever had, with this tick's expiries applied so a dry run plans
    // what a real run would do, and the tab list as the other half: a
    // dimension whose rows have all settled but whose tab is still standing in
    // the workspace is a reviewer that finished and was never released.
    //
    // Derived here rather than inside `dispatch_review` because it is not a
    // per-requested-review decision. A dimension can need reclaiming on a tick
    // that requests nothing at all -- which is the common case, since the
    // reviewer usually posts long after the push that asked for it.
    let reconciled: Vec<crate::ReviewRequest> = recorded
        .iter()
        .cloned()
        .map(|mut row| {
            if expired_ids.contains(&row.id) {
                row.state = crate::ReviewRequestState::Abandoned;
            }
            row
        })
        .collect();
    let teardown = crate::finished_workspaces(&routing, &root, pull_request, &reconciled, &tabs);
    let pr_facts = joined(pr_facts_read).unwrap_or_else(|| {
        Err(UsageError::Message(format!(
            "reading the facts of pull request {pull_request} from {repository} failed"
        )))
    })?;

    let previous = broker
        .store()
        .pull_request_observation(&repository, pull_request)
        .map_err(to_usage)?;
    let (mut facts, snapshot) = gather_change_facts(
        &root,
        joined(snapshot_read).flatten(),
        paths.clone(),
        classification.clone(),
        previous.as_ref(),
    );
    let classify = crate::phase_telemetry::span("review_run_classify");
    let change = match provider_files {
        Some(((files, complete), base_commit)) => classify_provider_change(
            &root,
            base_commit.as_deref(),
            files,
            complete,
            diff_read.and_then(joined).flatten(),
            snapshot.is_some(),
            &facts,
            &classification_policy,
            &pr_facts.current_labels,
        ),
        None => classify_local_change(
            &change_root,
            &root,
            &base,
            &facts,
            snapshot.is_some(),
            &classification_policy,
            &pr_facts.current_labels,
        )?,
    };
    drop(classify);
    facts.change = Some(change.clone());
    let eligible = crate::eligible_types(&trigger, &facts);
    let rule_actions = crate::rule_actions(&trigger, &facts, &eligible);
    // A provider-driven run must never present a local tracking ref as the
    // current target of the PR, nor use a snapshot of a different head.
    // A local run without a provider observation
    // can still schedule against the base it actually used to read the change.
    let base_commit = match &snapshot {
        Some(snapshot) if snapshot.head_commit == head => snapshot.base_commit.clone(),
        None if !parsed.from_provider => git_output(&change_root, &["rev-parse", &base])
            .ok()
            .map(|oid| oid.trim().to_string())
            .filter(|oid| !oid.is_empty()),
        _ => None,
    };
    if base_commit.is_none() {
        crate::phase_telemetry::add("review_run_base_unproven", std::time::Duration::ZERO);
    }
    let decisions = crate::schedule(
        &trigger,
        &eligible,
        &spend,
        &head,
        base_commit.as_deref(),
        now_ms(),
    );
    let dispatch: Vec<crate::ReviewDispatchAction> = decisions
        .iter()
        .filter_map(|decision| match decision {
            crate::ReviewTriggerDecision::Request { review_type, .. } => {
                Some(crate::dispatch_review(
                    &routing,
                    &reporting,
                    &root,
                    &repository,
                    review_type,
                    pull_request,
                    &head,
                    &tabs,
                    &in_flight,
                    // From `reconciled` rather than `recorded`: this tick's
                    // expiries are already applied there, so a review the
                    // router just gave up on is read as the abandoned row it
                    // has become.
                    crate::last_refusal(&reconciled, review_type),
                ))
            }
            _ => None,
        })
        .collect();

    let reviews: Vec<crate::ProjectedReview> = decisions
        .iter()
        .map(|decision| {
            // A waived dimension settles, so `schedule` reports it exactly as
            // it reports one already reviewed: `Skip`. Rendering that as
            // "skipped" would put a waiver and a completed review under the
            // same word on the pull request, which is the confusion #172 is
            // about. The ledger is consulted only for the `Skip` case and only
            // at this head, so nothing else can be relabelled by a waiver.
            let waiver = match decision {
                crate::ReviewTriggerDecision::Skip { .. } => {
                    crate::waiver_for(&reconciled, decision.review_type(), &head)
                }
                _ => None,
            };
            crate::ProjectedReview {
                review_type: decision.review_type().to_string(),
                state: match decision {
                    crate::ReviewTriggerDecision::Request { .. } => {
                        crate::ProjectedReviewState::Requested
                    }
                    crate::ReviewTriggerDecision::Defer { .. } => {
                        crate::ProjectedReviewState::Deferred
                    }
                    crate::ReviewTriggerDecision::Skip { .. } if waiver.is_some() => {
                        crate::ProjectedReviewState::Waived
                    }
                    crate::ReviewTriggerDecision::Skip { .. } => {
                        crate::ProjectedReviewState::Skipped
                    }
                },
                detail: waiver.map(|waiver| format!("{}: {}", waiver.who, waiver.reason)),
            }
        })
        .collect();
    let mut reviews = reviews;
    reviews.extend(auto_waived_reviews(&rule_actions));
    let projection_actions = crate::project(
        &projection_policy,
        &crate::ReviewProjection {
            head: Some(head.clone()),
            reviews,
            classification: classification.clone(),
            conflicts: Vec::new(),
            quality_report: None,
            change: Some(change.clone()),
            rule_labels: rule_labels(&rule_actions),
        },
        &pr_facts,
    );

    let mut plan = crate::plan_execution(
        &dispatch,
        &projection_actions,
        &teardown,
        pull_request,
        &repository,
    );
    let rule_comments = plan_rule_comments_for(
        &trigger,
        &projection_policy,
        &facts,
        snapshot.is_some(),
        &pr_facts,
        &crate::RuleCommentContext {
            pull_request,
            head: head.clone(),
            base: snapshot
                .as_ref()
                .map(|snapshot| snapshot.base_ref.clone())
                .filter(|base_ref| !base_ref.is_empty())
                .unwrap_or_else(|| base.clone()),
        },
    );
    // After the projection, so the review record is current before a rule's
    // comment points at it.
    for action in &rule_comments.actions {
        plan.gh.push(crate::GhCall {
            review_type: None,
            purpose: action.reason(pull_request),
            args: action.gh_args(&repository, pull_request),
            destructive: matches!(action, crate::RuleCommentAction::Delete { .. }),
        });
    }
    let with_rule_comments = |mut report: serde_json::Value| {
        report["rule_comments"] = serde_json::json!(rule_comments.decisions);
        report
    };

    if parsed.dry_run {
        return Ok(with_rule_comments(build_review_run_report(
            &base,
            &head,
            pull_request,
            &plan,
            &[],
            &[],
            &expired,
            facts.trigger,
            false,
        )));
    }

    // Automatic waivers (#584) are recorded through the same ledger write as
    // `review waive`, bound to this head, before anything is projected that
    // shows them. One already written at this head is left alone, and a
    // satisfied review is never replaced by an excuse.
    // A waiver binds to the head that was classified. Re-read it right before
    // writing: a push between classification and here must not carry an
    // excuse onto code nobody measured. Unreadable counts as moved.
    let head_unchanged = rule_actions.waivers.is_empty() || {
        let current = if parsed.from_provider {
            read_pull_request_head(&root, &repository, pull_request)
        } else {
            git_output(&change_root, &["rev-parse", "HEAD"])
                .ok()
                .map(|head| head.trim().to_string())
        };
        current.as_deref() == Some(head.as_str())
    };
    if !head_unchanged {
        eprintln!(
            "Warning: {repository}#{pull_request} is no longer at {} after it was \
             classified; no automatic waiver was written. The next run classifies the new head.",
            short_sha(&head)
        );
    }
    for planned in rule_actions.waivers.iter().filter(|_| head_unchanged) {
        if crate::waiver_for(&reconciled, &planned.review_type, &head).is_some() {
            continue;
        }
        if let Some(existing) = broker
            .store()
            .latest_review_request(&repository, pull_request, &planned.review_type, Some(&head))
            .map_err(to_usage)?
            && existing.state == crate::ReviewRequestState::Satisfied
        {
            continue;
        }
        let waiver = crate::ReviewWaiver::new(Some(&auto_waiver_author(planned)), &planned.reason);
        broker
            .store()
            .waive_review_request(
                &repository,
                pull_request,
                &planned.review_type,
                &head,
                &waiver.detail(),
                now_ms(),
            )
            .map_err(to_usage)?;
    }

    // Record before performing. See `review_execution`'s module comment: a
    // crash after this point costs a missed review, and a crash before it would
    // cost a duplicated one.
    let mut recorded_now = Vec::new();
    let mut skipped = Vec::new();
    // Which row answers for which dimension, so a `gh` call that fails can
    // reopen exactly the review it failed to ask for.
    let mut rows_by_type: std::collections::BTreeMap<String, i64> =
        std::collections::BTreeMap::new();
    for write in &plan.ledger {
        let (request, created) = broker
            .store()
            .record_review_request_with_trigger(
                &repository,
                pull_request,
                &write.review_type,
                &head,
                base_commit.as_deref(),
                write.backend,
                facts.trigger,
                now_ms(),
            )
            .map_err(to_usage)?;
        if !created {
            skipped.push(serde_json::json!({
                "review_type": write.review_type,
                "why": "already recorded for this head",
                "state": request.state,
            }));
            continue;
        }
        if write.state != crate::ReviewRequestState::Requested {
            broker
                .store()
                .set_review_request_state(
                    request.id,
                    write.state,
                    write.detail.as_deref(),
                    now_ms(),
                )
                .map_err(to_usage)?;
        }
        rows_by_type.insert(write.review_type.clone(), request.id);
        recorded_now.push(write.review_type.clone());
    }

    // Every GitHub write goes through the coordinated lane, which takes the
    // repository write lock and records the operation. A failed call stops the
    // tick: the rest of the projection describes a pull request state this one
    // was supposed to establish.
    //
    // Before it stops, the review that call was asking for goes back to
    // `abandoned`. The ledger's unique index makes a row permanent for its
    // head, so leaving it at `requested` would mean one failed `gh` call
    // settles that dimension forever -- the next tick would read the row,
    // count it as spend, and skip. `abandoned` is the one state the router may
    // ask about again, which is what turns a transient GitHub failure into a
    // retry instead of a silently missing review.
    let mut performed = Vec::new();
    let _github_writes = crate::phase_telemetry::span("review_run_github_writes");
    for call in &plan.gh {
        let report = broker
            .run_coordinated_operation(crate::CoordinatedCommand {
                session_id: session_id.expect("a non-dry run requires a session"),
                provider: crate::OperationProvider::Github,
                repository: Some(repository.clone()),
                resolved_target: None,
                scope: Some(format!("pr/{pull_request}")),
                declared_effect: Some(if call.destructive {
                    crate::OperationEffect::Destructive
                } else {
                    crate::OperationEffect::Write
                }),
                destructive_confirmed: call.destructive,
                cross_session: None,
                ref_write_acknowledged: false,
                authorization_reason: Some(call.purpose.clone()),
                args: call.args.clone(),
            })
            .map_err(to_usage)?;
        // What the provider said, classified. Built for every call because the
        // failing branch below needs it in two places and the report needs it
        // whether or not a review row is attached to this call.
        let refusal = if report.stdout_truncated || report.stderr_truncated {
            crate::ReviewRefusal::from_provider_output(
                "",
                "",
                "provider output was truncated; refusal evidence is incomplete",
            )
        } else {
            crate::ReviewRefusal::from_provider_output(
                &report.stdout,
                &report.stderr,
                &format!("the coordinated GitHub write failed: {}", call.purpose),
            )
        };
        performed.push(serde_json::json!({
            "purpose": call.purpose,
            "operation_id": report.operation.id,
            "success": report.command_success,
            // Why it failed, in the provider's own words and as a class. #173:
            // this was dropped, so a spent quota reached the operator as a row
            // indistinguishable from "not requested yet".
            "refusal": (!report.command_success).then(|| refusal.clone()),
        }));
        if !report.command_success {
            if let Some(id) = call
                .review_type
                .as_deref()
                .and_then(|review_type| rows_by_type.get(review_type))
            {
                broker
                    .store()
                    .set_review_request_state(
                        *id,
                        crate::ReviewRequestState::Abandoned,
                        // The classification and the provider's words, not the
                        // fact that something failed -- which the state
                        // already said. `abandoned` is where a refused review
                        // lands, and until now the row could not say whether
                        // waiting would help (#173).
                        Some(&refusal.detail()),
                        now_ms(),
                    )
                    .map_err(to_usage)?;
            }
            // The report still goes out: it names the operation that failed
            // and the row that went back to `abandoned`, which is what a
            // caller needs to decide whether to retry.
            print_json(&with_rule_comments(build_review_run_report(
                &base,
                &head,
                pull_request,
                &plan,
                &performed,
                &skipped,
                &expired,
                facts.trigger,
                true,
            )))?;
            // The classification rides on the error too. A caller that only
            // reads exit status and stderr is the common case, and it is the
            // one that spent 48 hours not knowing in #173.
            return Err(UsageError::Message(format!(
                "coordinated GitHub write failed: {} [{}]",
                call.purpose,
                refusal.detail()
            )));
        }
    }

    // The tick acted, so this look becomes the one the next tick compares
    // against. Deliberately last: recording it earlier would mean a tick that
    // failed part-way had already declared the transition handled, and the
    // next tick would see `Scheduled` and never retry what it missed.
    if let Some(snapshot) = snapshot.as_ref() {
        broker
            .store()
            .record_pull_request_observation(&crate::PullRequestObservation {
                repository: repository.clone(),
                pr_number: pull_request,
                head_commit: snapshot.head_commit.clone(),
                base_ref: snapshot.base_ref.clone(),
                base_commit: snapshot.base_commit.clone(),
                is_draft: snapshot.is_draft,
                state: snapshot.state.clone(),
                dismissed_reviews: snapshot.dismissed_reviews,
                observed_at: now_ms(),
            })
            .map_err(to_usage)?;
    }

    Ok(with_rule_comments(build_review_run_report(
        &base,
        &head,
        pull_request,
        &plan,
        &performed,
        &skipped,
        &expired,
        facts.trigger,
        true,
    )))
}

/// Route every open pull request in a repository, once.
///
/// One bounded foreground pass, in the same shape as `watch pr tick` and for
/// the same reason: **the broker never starts a background poller.** A daemon
/// inside a coordination tool is a second thing to supervise, it holds the
/// machine-wide database open for its whole life, and it fails silently by
/// construction because nobody is watching the thing that watches. A command
/// that does one pass and exits can be run by cron, by a CI schedule, by a
/// hook, or by a person, and each of those already has a way to tell you it
/// stopped.
///
/// The bound matters as much as the pass. `--limit` caps how many pull requests
/// one invocation touches, so a repository with sixty open pull requests costs
/// a predictable number of provider calls rather than however many there happen
/// to be.
///
/// A pull request that fails is recorded and skipped, not fatal: one
/// unreachable pull request must not stop the other fifty-nine from being
/// routed.
pub(super) fn run_review_tick(parsed: Parsed) -> Result<(), UsageError> {
    let repository = parsed
        .repository
        .clone()
        .ok_or_else(|| UsageError::Message("review tick requires --repo <owner/name>".into()))?;
    if parsed.session.is_none() && !parsed.dry_run {
        return Err(UsageError::Message(
            "review tick requires --session <id>, or --dry-run to plan only".into(),
        ));
    }
    let limit = parsed.limit.unwrap_or(20).clamp(1, 100);

    let root = {
        let broker = open_broker(true)?;
        broker.main_root().to_path_buf()
    };
    let open = list_open_pull_requests(&root, &repository, limit)?;

    let mut visited = Vec::new();
    for pull_request in &open {
        let mut one = parsed.clone();
        one.pr_number = Some(*pull_request);
        // A sweep stands in no pull request's checkout, so it always reads the
        // change from the provider.
        one.from_provider = true;
        match run_review_run(one) {
            Ok(report) => visited.push(serde_json::json!({
                "pull_request": pull_request,
                "trigger": report.get("trigger").cloned(),
                // The head every handoff below was decided against. An adapter
                // needs it to check out the right commit and to close the row
                // it was actually handed, rather than whatever the most recent
                // push made current in between.
                "head": report.get("head").cloned(),
                "requested": report
                    .get("plan")
                    .and_then(|plan| plan.get("ledger"))
                    .cloned(),
                // Carried whole, not counted: a sweep exists so that one
                // adapter invocation can start every review it produced, and a
                // count would force the adapter to re-run `review run` per
                // pull request to learn what it was handed.
                "chau7_handoff": report.get("chau7_handoff").cloned(),
                // Carried for the same reason as the handoffs: the adapter
                // performs both, and a sweep that reported only what to start
                // would leak a tab per finished review across the repository.
                "chau7_teardown": report.get("chau7_teardown").cloned(),
                "expired": report.get("expired").cloned(),
                "ok": true,
            })),
            // A pull request that cannot be routed is reported and left
            // behind. Stopping here would let one unreachable pull request
            // decide that none of the others get reviewed.
            Err(error) => visited.push(serde_json::json!({
                "pull_request": pull_request,
                "ok": false,
                "error": match error {
                    UsageError::Message(message) => message,
                    UsageError::Exit { message, .. } => message,
                    UsageError::Help => "usage".to_string(),
                    UsageError::SilentExit(code) => format!("exited with code {code}"),
                },
            })),
        }
    }

    print_json(&serde_json::json!({
        "repository": repository,
        "limit": limit,
        "open_pull_requests": open.len(),
        "performed": !parsed.dry_run,
        "visited": visited,
    }))
}

/// Open pull request numbers, oldest first, capped.
///
/// Oldest first so a repository with more open pull requests than `--limit`
/// makes progress on a fixed set rather than re-routing whatever happens to be
/// newest every pass and never reaching the rest.
pub(super) fn list_open_pull_requests(
    root: &Path,
    repository: &str,
    limit: u32,
) -> Result<Vec<i64>, UsageError> {
    let output = std::process::Command::new("gh")
        .current_dir(root)
        .args([
            "pr",
            "list",
            "--repo",
            repository,
            "--state",
            "open",
            "--limit",
            &limit.to_string(),
            "--json",
            "number",
        ])
        .output()
        .map_err(|error| UsageError::Message(format!("gh pr list: {error}")))?;
    if !output.status.success() {
        return Err(UsageError::Message(format!(
            "cannot list open pull requests in {repository}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let json: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| UsageError::Message(format!("gh pr list returned no JSON: {error}")))?;
    let mut numbers: Vec<i64> = json
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row["number"].as_i64())
                .collect()
        })
        .unwrap_or_default();
    numbers.sort_unstable();
    Ok(numbers)
}

/// The tab snapshot, or none.
///
/// An absent snapshot is not an error: it means "no tabs", and routing then
/// defers every Chau7 review rather than spawning into a workspace it cannot
/// see. That is the safe reading, and it is what makes `review run` usable from
/// a cron that has no Chau7 access at all -- it still records, mentions bots,
/// and projects.
pub(super) fn read_tab_snapshot(parsed: &Parsed) -> Result<Vec<crate::Chau7Tab>, UsageError> {
    let Some(path) = parsed.tabs_file.as_deref() else {
        return Ok(Vec::new());
    };
    let raw = std::fs::read_to_string(path)
        .map_err(|error| UsageError::Message(format!("cannot read {}: {error}", path.display())))?;
    serde_json::from_str(&raw).map_err(|error| {
        UsageError::Message(format!(
            "tab snapshot is not a Chau7 tab_list array: {error}"
        ))
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_review_run_report(
    base: &str,
    head: &str,
    pull_request: i64,
    plan: &crate::ReviewExecutionPlan,
    performed: &[serde_json::Value],
    skipped: &[serde_json::Value],
    expired: &[crate::ExpiredReview],
    trigger: Option<crate::ReviewTrigger>,
    executed: bool,
) -> serde_json::Value {
    serde_json::json!({
        "base": base,
        "head": head,
        "pull_request": pull_request,
        // Which transition this tick decided had happened. Absent when the
        // provider could not be reached, which is itself worth seeing: the
        // whole rule set then ran against a change nobody could describe.
        "trigger": trigger,
        "plan": plan,
        "performed": executed,
        "github_operations": performed,
        "already_recorded": skipped,
        // Reviews this tick stopped waiting for, and therefore may re-ask. An
        // entry here every tick means something starts reviews and never
        // reports back, which is worth more attention than the retry it causes.
        "expired": expired,
        // The one thing the broker cannot do itself. An adapter with Chau7
        // access starts these, then closes each row with
        // `aethyme broker advanced review state --repo <r> --pr <n> --type <t> --state <s>`.
        "chau7_handoff": plan.chau7,
        // Tabs to close, performed before `chau7_handoff` is started: a tick
        // may reclaim a dimension's workspace and dispatch a new review of
        // that same dimension into it, and the other order spawns into an
        // occupied directory.
        "chau7_teardown": plan.chau7_close,
    })
}

/// Print the review ledger for a repository, or for one pull request in it.
///
/// The executor writes this table and nothing reads it back, which is the
/// difference between a review that is missing and a review that is missing
/// silently. A row carries who was asked, for which head, and how it ended, so
/// "why was there no security review on #412" is answered by one command
/// rather than by reading the router's source.
pub(super) fn run_review_ledger(parsed: Parsed) -> Result<(), UsageError> {
    let repository = parsed
        .repository
        .clone()
        .ok_or_else(|| UsageError::Message("review ledger requires --repo <owner/name>".into()))?;
    let mut broker = open_broker(true)?;
    let rows = match parsed.pr_number {
        Some(pull_request) => broker
            .store()
            .review_requests_for_pr(&repository, pull_request),
        None => broker.store().review_requests_for_repository(&repository),
    }
    .map_err(to_usage)?;

    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }
    if rows.is_empty() {
        out!("No reviews recorded for {repository}.");
        return Ok(());
    }
    for row in &rows {
        let head = &row.head_commit[..12.min(row.head_commit.len())];
        out!(
            "#{:<5} {:<10} {:<10} {:<16} {head}",
            row.pr_number,
            row.review_type,
            row.state.label(),
            row.backend
        );
        if let Some(detail) = &row.detail {
            out!("        {detail}");
        }
    }
    Ok(())
}

/// Report what became of one review, or record a provider completion that was
/// never requested by Aethyme.
///
/// This is the other half of `review run`'s handoff. The broker decides and
/// records; a Chau7 adapter or a provider bot performs, and closes the row
/// here. Without it the ledger only ever says `requested`, and the router's
/// concurrency slots fill up and never drain.
///
/// `--head` names the request being reported. For a completion without
/// `--head`, an exact completion-head match is used; if none exists, the
/// result is recorded as unsolicited. Naming a head is therefore required for
/// a late result whose completion commit differs from the request it belongs
/// to.
/// Refuse a `--head` abbreviation that is not hex of a usable length, with the
/// message head resolution gives. Reads no broker state.
fn refuse_malformed_review_head(prefix: &str) -> Result<(), UsageError> {
    match crate::review::resolve_review_head_prefix(std::iter::empty::<&str>(), prefix) {
        Err(crate::review::HeadPrefixError::Malformed(message)) => {
            Err(UsageError::Message(message))
        }
        _ => Ok(()),
    }
}

pub(super) fn run_review_state(parsed: Parsed) -> Result<(), UsageError> {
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
pub(super) fn run_review_waive(parsed: Parsed) -> Result<(), UsageError> {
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

pub(super) fn run_review(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or_else(|| {
            UsageError::Message(
                "review requires plan, run, ledger, state, waive, register, show, request, unlock, reassign, or abandon"
                    .into(),
            )
        })?;
    if parsed.positional.len() != 1 {
        return Err(UsageError::Message(format!(
            "review {action} accepts no positional arguments"
        )));
    }
    // `plan` is the only review action that is about a change rather than a
    // session: it answers "what would this repository do about this diff", and
    // it performs nothing, so it neither needs nor should require a session.
    if action == "plan" {
        return run_review_plan(parsed);
    }
    // Needs neither a session nor a broker store: a CI checkout can run it.
    if action == "boundary-check" {
        return super::boundary_check::run_review_boundary_check(parsed);
    }
    if action == "run" {
        let report = run_review_run(parsed)?;
        return print_json(&report);
    }
    // A sweep over every open pull request, which is `run` repeated. It takes
    // its own `--session` check rather than the shared one below because
    // `--dry-run` must stay usable without one, exactly as it is for `run`.
    if action == "tick" {
        return run_review_tick(parsed);
    }
    // `ledger` and `state` are about the router's ledger rather than a
    // session's review lifecycle, so they take a repository instead of the
    // `--session` every action below requires. `ledger` reads and `state` is
    // written by whoever performed the review, which is never this broker.
    if action == "ledger" {
        return run_review_ledger(parsed);
    }
    if action == "state" {
        return run_review_state(parsed);
    }
    // Beside `state` rather than below: a waiver is about a pull request, not
    // about a session, so requiring `--session` would tie a decision about a
    // commit to the lifetime of a worktree.
    if action == "waive" {
        return run_review_waive(parsed);
    }
    let session_id = parsed
        .session
        .ok_or_else(|| UsageError::Message(format!("review {action} requires --session <id>")))?;
    match action {
        "register" => {
            let repository = parsed.repository.as_deref().ok_or_else(|| {
                UsageError::Message(
                    "review register requires --session <id> --repo <owner/name> --pr <number>"
                        .into(),
                )
            })?;
            let pr_number = parsed.pr_number.ok_or_else(|| {
                UsageError::Message(
                    "review register requires --session <id> --repo <owner/name> --pr <number>"
                        .into(),
                )
            })?;
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let policy = crate::ReviewPolicy::load(broker.main_root())?;
            let session = broker.store().session(session_id)?;
            let snapshot = crate::load_review_provider_snapshot(
                Path::new(&session.worktree_path),
                repository,
                pr_number,
                &policy,
            )?;
            let report =
                broker.register_review_lifecycle(session_id, repository, &snapshot, now_ms())?;
            render_review_report(&report, parsed.json)?;
        }
        "show" => {
            let mut broker = open_broker(true)?;
            let lifecycle = broker
                .store()
                .review_lifecycle_for_session(session_id)?
                .ok_or(crate::BrokerError::ReviewLifecycleNotFound(session_id))?;
            let policy = crate::ReviewPolicy::load(broker.main_root())?;
            let report = crate::ReviewLifecycleReport {
                next_action: review_next_action(&lifecycle),
                policy,
                lifecycle,
                changed: false,
                operation_id: None,
                non_blocking_feedback: true,
            };
            render_review_report(&report, parsed.json)?;
        }
        "request" | "unlock" => {
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let lifecycle = broker
                .store()
                .review_lifecycle_for_session(session_id)?
                .ok_or(crate::BrokerError::ReviewLifecycleNotFound(session_id))?;
            let session = broker.store().session(session_id)?;
            if session.status.is_closed() {
                return Err(UsageError::Message(format!(
                    "session {session_id} is closed; `review show` remains available for diagnostics, but review mutations require `aethyme broker advanced review reassign --session {session_id} --to-session <live-id> --reason <text>` or `aethyme broker advanced review abandon --session {session_id} --reason <text>`"
                )));
            }
            let policy = crate::ReviewPolicy::load(broker.main_root())?;
            let repository = lifecycle
                .repository
                .strip_prefix("github.com/")
                .unwrap_or(&lifecycle.repository);
            let snapshot = crate::load_review_provider_snapshot(
                Path::new(&session.worktree_path),
                repository,
                lifecycle.pr_number,
                &policy,
            )?;
            let report = if action == "request" {
                broker.request_review(session_id, &snapshot, now_ms())?
            } else {
                broker.unlock_review_validation(session_id, &snapshot, now_ms())?
            };
            render_review_report(&report, parsed.json)?;
        }
        "reassign" => {
            let to_session_id = parsed.to_session.ok_or_else(|| {
                UsageError::Message(
                    "review reassign requires --session <closed-id> --to-session <live-id> --reason <text>"
                        .into(),
                )
            })?;
            let reason = parsed.reason.as_deref().ok_or_else(|| {
                UsageError::Message(
                    "review reassign requires --session <closed-id> --to-session <live-id> --reason <text>"
                        .into(),
                )
            })?;
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let report =
                broker.reassign_review_lifecycle(session_id, to_session_id, reason, now_ms())?;
            render_review_report(&report, parsed.json)?;
        }
        "abandon" => {
            let reason = parsed.reason.as_deref().ok_or_else(|| {
                UsageError::Message("review abandon requires --session <id> --reason <text>".into())
            })?;
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let report = broker.abandon_review_lifecycle(session_id, reason, now_ms())?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!(
                    "Review lifecycle {} abandoned; {}",
                    report.lifecycle.id,
                    report.next_action
                );
            }
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown review action {other:?}; expected plan, run, ledger, state, register, show, request, unlock, reassign, or abandon"
            )));
        }
    }
    Ok(())
}

pub(super) fn render_review_report(
    report: &crate::ReviewLifecycleReport,
    json: bool,
) -> Result<(), UsageError> {
    if json {
        out!("{}", serde_json::to_string_pretty(report)?);
    } else {
        out!(
            "Review lifecycle {}: {}{}",
            report.lifecycle.id,
            report.lifecycle.state.as_str(),
            if report.changed { " (advanced)" } else { "" }
        );
        out!(
            "  session/queue: {} / {}",
            report.lifecycle.session_id,
            report
                .lifecycle
                .queue_entry_id
                .map(|id| id.to_string())
                .unwrap_or_else(|| "not yet verified".into())
        );
        out!(
            "  repository/PR: {} / #{}",
            report.lifecycle.repository,
            report.lifecycle.pr_number
        );
        out!("  commit: {}", report.lifecycle.commit_sha);
        if let Some(operation_id) = report.operation_id {
            out!("  coordinated operation: {operation_id}");
        }
        out!("  next: {}", report.next_action);
    }
    Ok(())
}

pub(super) fn review_next_action(lifecycle: &crate::ReviewLifecycle) -> String {
    match lifecycle.state {
        crate::ReviewLifecycleState::DraftOpened => {
            format!("aethyme broker submit --session {}", lifecycle.session_id)
        }
        crate::ReviewLifecycleState::LocalSubmissionVerified
        | crate::ReviewLifecycleState::ReplacementCommitSubmitted => {
            format!(
                "aethyme broker advanced review request --session {}",
                lifecycle.session_id
            )
        }
        crate::ReviewLifecycleState::ReviewRequested => {
            format!(
                "aethyme broker advanced review show --session {}",
                lifecycle.session_id
            )
        }
        crate::ReviewLifecycleState::ChangesRequested => {
            "commit the replacement through the accepted session, then submit it".into()
        }
        crate::ReviewLifecycleState::ReviewSatisfied => {
            format!(
                "aethyme broker advanced review unlock --session {}",
                lifecycle.session_id
            )
        }
        crate::ReviewLifecycleState::ValidationUnlocked => {
            "validation is explicitly unlocked".into()
        }
    }
}

// ---------------------------------------------------------------------------
// Change classification (#584)
// ---------------------------------------------------------------------------

/// Classify the change between `base` and `HEAD` in `change_root`.
///
/// `policy_root` is where the policy and the consumer inventory are read,
/// matching where the review policies come from.
pub(super) fn classify_local_change(
    change_root: &Path,
    policy_root: &Path,
    base: &str,
    facts: &crate::ChangeFacts,
    provenance_known: bool,
    policy: &crate::ChangeClassificationPolicy,
    labels: &[String],
) -> Result<crate::ChangeClassification, UsageError> {
    let range = format!("{base}...HEAD");
    let files = crate::parse_numstat_z(&git_output(
        change_root,
        &["diff", "--numstat", "-z", "--no-color", &range],
    )?);
    let diff = git_output(
        change_root,
        &["diff", "--no-color", "--no-ext-diff", &range],
    )
    .ok()
    .map(|text| text.lines().map(String::from).collect::<Vec<_>>());
    // Generated-file attributes come from the base, never the change itself.
    // A local numstat is the whole change.
    Ok(classify_with(
        policy_root,
        base,
        files,
        true,
        diff,
        facts,
        provenance_known,
        policy,
        labels,
    ))
}

/// Classify a pull request from what the provider reports.
///
/// The diff text comes from `gh pr diff`; when it cannot be read the contract
/// scan is reported unknown rather than clean. `diff` is
/// [`read_pull_request_diff`]'s answer, read by the caller alongside its other
/// provider reads.
#[allow(clippy::too_many_arguments)]
pub(super) fn classify_provider_change(
    policy_root: &Path,
    base_commit: Option<&str>,
    files: Vec<crate::ChangedFile>,
    files_complete: bool,
    diff: Option<Vec<String>>,
    provenance_known: bool,
    facts: &crate::ChangeFacts,
    policy: &crate::ChangeClassificationPolicy,
    labels: &[String],
) -> crate::ChangeClassification {
    // Generated-file attributes come from the pull request's base commit;
    // without it the attributes are unknown and every file counts.
    classify_with(
        policy_root,
        base_commit.unwrap_or_default(),
        files,
        files_complete,
        diff,
        facts,
        provenance_known,
        policy,
        labels,
    )
}

/// The pull request's unified diff as lines, read-only; `None` when it cannot
/// be read.
fn read_pull_request_diff(root: &Path, repository: &str, pull_request: i64) -> Option<Vec<String>> {
    std::process::Command::new("gh")
        .current_dir(root)
        .args([
            "pr",
            "diff",
            &pull_request.to_string(),
            "--repo",
            repository,
            "--color",
            "never",
        ])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(String::from)
                .collect::<Vec<_>>()
        })
}

#[allow(clippy::too_many_arguments)]
fn classify_with(
    policy_root: &Path,
    attributes_base: &str,
    files: Vec<crate::ChangedFile>,
    files_complete: bool,
    diff: Option<Vec<String>>,
    facts: &crate::ChangeFacts,
    provenance_known: bool,
    policy: &crate::ChangeClassificationPolicy,
    labels: &[String],
) -> crate::ChangeClassification {
    let paths: Vec<String> = files.iter().map(|file| file.path.clone()).collect();
    let extra_signal_paths = diff.as_deref().map(diff_paths).unwrap_or_default();
    // A configured inventory that is missing means the scan cannot run; only
    // the default one may be absent, meaning nothing is tracked.
    let inventory_missing =
        policy.contract_doc_configured && !policy_root.join(&policy.contract_doc).is_file();
    let contract_symbols = diff.filter(|_| !inventory_missing).and_then(|lines| {
        crate::contract_check::touched_symbols_for_classification(
            policy_root,
            &policy.contract_doc,
            &lines,
        )
        .ok()
    });
    crate::classify_change(
        policy,
        &crate::ChangeInputs {
            generated: crate::linguist_generated_paths(policy_root, attributes_base, &paths),
            files,
            contract_symbols,
            from_fork: facts.from_fork,
            first_time_contributor: facts.first_time_contributor,
            authored_by_model: facts.authored_by_model.is_some(),
            provenance_known,
            files_complete,
            extra_signal_paths,
            declared_risk: facts.classification.risk.clone(),
            boundary_evidence: crate::BoundaryEvidence {
                labels: labels.to_vec(),
                trailer_reason: facts.classification.boundary_exempt.clone(),
            },
        },
    )
}

/// Every path a unified diff names on either side: rename and copy sources
/// and the `---`/`+++` headers, so a path the change moves away from still
/// reaches the path-based signals.
fn diff_paths(lines: &[String]) -> Vec<String> {
    let mut paths = std::collections::BTreeSet::new();
    for line in lines {
        let path = line
            .strip_prefix("rename from ")
            .or_else(|| line.strip_prefix("rename to "))
            .or_else(|| line.strip_prefix("copy from "))
            .or_else(|| line.strip_prefix("--- a/"))
            .or_else(|| line.strip_prefix("+++ b/"));
        if let Some(path) = path {
            paths.insert(path.trim_end().to_string());
        }
    }
    paths.into_iter().collect()
}

/// Who an automatic waiver names: the rule, never a person.
fn auto_waiver_author(planned: &crate::PlannedWaiver) -> String {
    format!("aethyme review rule `{}`", planned.rule)
}

/// Each automatic waiver as the pull request shows it.
fn auto_waived_reviews(actions: &crate::RuleActions) -> Vec<crate::ProjectedReview> {
    actions
        .waivers
        .iter()
        .map(|planned| crate::ProjectedReview {
            review_type: planned.review_type.clone(),
            state: crate::ProjectedReviewState::Waived,
            detail: Some(format!(
                "{}: {}",
                auto_waiver_author(planned),
                planned.reason
            )),
        })
        .collect()
}

/// The labels matching rules asked for, in rule order.
fn rule_labels(actions: &crate::RuleActions) -> Vec<String> {
    actions
        .labels
        .iter()
        .map(|label| label.label.clone())
        .collect()
}

/// The pull request's current head, read-only; `None` when it cannot be read.
fn read_pull_request_head(root: &Path, repository: &str, pull_request: i64) -> Option<String> {
    let output = std::process::Command::new("gh")
        .current_dir(root)
        .args([
            "pr",
            "view",
            &pull_request.to_string(),
            "--repo",
            repository,
            "--json",
            "headRefOid",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    json["headRefOid"].as_str().map(String::from)
}

#[cfg(test)]
mod review_thread_command_tests {
    use super::*;

    #[test]
    fn generated_thread_commands_use_only_the_allowlisted_graphql_mutations() {
        let lookup = review_thread_gh_args(
            crate::gh_ref_guard::REVIEW_THREAD_LOOKUP_QUERY,
            "PRRT_kwDOabc",
            None,
        );
        let reply = review_thread_gh_args(
            crate::gh_ref_guard::REVIEW_THREAD_REPLY_QUERY,
            "PRRT_kwDOabc",
            Some("reply text"),
        );
        let resolve = review_thread_gh_args(
            crate::gh_ref_guard::REVIEW_THREAD_RESOLVE_QUERY,
            "PRRT_kwDOabc",
            None,
        );
        assert_eq!(
            crate::classify_gh(&lookup),
            Some(crate::OperationEffect::Read)
        );
        assert_eq!(
            crate::gh_ref_guard::assess(&lookup, "o/r"),
            crate::gh_ref_guard::Verdict::NoRefWrite
        );
        for args in [&reply, &resolve] {
            assert_eq!(
                crate::classify_gh(args),
                Some(crate::OperationEffect::Write)
            );
            assert_eq!(
                crate::gh_ref_guard::assess(args, "o/r"),
                crate::gh_ref_guard::Verdict::SafeWrite
            );
        }
    }

    #[test]
    fn thread_preflight_requires_the_exact_repository_and_pull_request() {
        let response = serde_json::json!({
            "data": {
                "node": {
                    "id": "PRRT_kwDOabc",
                    "pullRequest": {
                        "number": 42,
                        "repository": { "nameWithOwner": "Owner/Repo" }
                    }
                }
            }
        });
        assert!(review_thread_matches_target(
            &response,
            "PRRT_kwDOabc",
            "owner/repo",
            42
        ));
        assert!(!review_thread_matches_target(
            &response,
            "PRRT_other",
            "owner/repo",
            42
        ));
        assert!(!review_thread_matches_target(
            &response,
            "PRRT_kwDOabc",
            "owner/other",
            42
        ));
        assert!(!review_thread_matches_target(
            &response,
            "PRRT_kwDOabc",
            "owner/repo",
            7
        ));
    }
}
