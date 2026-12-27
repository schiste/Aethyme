fn gh(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_string()).collect()
}

fn scope(args: &[&str]) -> Option<String> {
    resource_lock_scope(OperationProvider::Github, &gh(args))
}

fn review_thread_api(query: &str, thread_id: &str, body: Option<&str>) -> Vec<String> {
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

fn issue_plan(identity: &str, watermark: Option<i64>) -> CreatePlan {
    CreatePlan {
        collection: "issue".into(),
        identity_field: "title".into(),
        identity: identity.into(),
        watermark,
    }
}

fn listed(entries: &[(i64, &str)]) -> Vec<serde_json::Value> {
    entries
        .iter()
        .map(|(number, title)| {
            json!({
                "number": number,
                "title": title,
                "url": format!("https://github.com/o/r/issues/{number}"),
            })
        })
        .collect()
}

/// The subcommand is what decides whether a command is labelled at all, and
/// `gh` accepts flags in front of it.
#[test]
fn the_subcommand_is_found_behind_leading_flags_but_never_inside_one() {
    assert_eq!(
        gh_subcommand(&gh(&["issue", "create", "--title", "x"])),
        Some(("issue", "create"))
    );
    assert_eq!(
        gh_subcommand(&gh(&["--repo", "o/r", "issue", "create"])),
        Some(("issue", "create"))
    );
    // `issue` here is the value of `--title`, not the command.
    assert_eq!(
        gh_subcommand(&gh(&["--title", "issue", "create", "later"])),
        Some(("create", "later"))
    );
}

#[test]
fn open_pr_cache_invalidation_tracks_topology_flags_not_body_values() {
    for argv in [
        vec!["pr", "create"],
        vec!["pr", "close", "506"],
        vec!["pr", "reopen", "506"],
        vec!["pr", "merge", "506"],
        vec!["pr", "update-branch", "506"],
        vec![
            "--repo",
            "acme/project",
            "pr",
            "edit",
            "506",
            "--base",
            "main",
        ],
        vec!["pr", "edit", "506", "--base=release"],
        vec!["pr", "edit", "506", "-B", "release"],
    ] {
        assert!(gh_pr_topology_write(&gh(&argv)), "{argv:?}");
    }

    for argv in [
        vec!["pr", "list", "--state", "closed"],
        vec!["pr", "edit", "506", "--body", "--base"],
        vec!["pr", "edit", "506", "-b", "-B"],
        vec!["pr", "edit", "506", "--body=state=closed --base=release"],
        vec!["pr", "edit", "506", "--title", "close this PR"],
        vec!["issue", "edit", "506", "--body=--base=release"],
    ] {
        assert!(!gh_pr_topology_write(&gh(&argv)), "{argv:?}");
    }

    assert!(should_invalidate_open_pr_listing(
        OperationProvider::Github,
        &gh(&["pr", "update-branch", "506"]),
        OperationStatus::Succeeded,
    ));
    assert!(should_invalidate_open_pr_listing(
        OperationProvider::Github,
        &gh(&["pr", "update-branch", "506"]),
        OperationStatus::OutcomeUnknown,
    ));
    assert!(!should_invalidate_open_pr_listing(
        OperationProvider::Github,
        &gh(&["pr", "update-branch", "506"]),
        OperationStatus::Failed,
    ));
    assert!(!should_invalidate_open_pr_listing(
        OperationProvider::Git,
        &gh(&["pr", "update-branch", "506"]),
        OperationStatus::Succeeded,
    ));
}

/// Every spelling `gh` accepts for a label has to be seen, because a label
/// this misses is one the pre-flight check cannot refuse (#184).
#[test]
fn labels_are_collected_across_spellings_repetitions_and_comma_lists() {
    assert_eq!(
        gh_requested_labels(&gh(&[
            "issue",
            "create",
            "--title",
            "t",
            "--label",
            "bug,dette",
            "-l",
            "area:broker",
            "--label=chore",
        ])),
        vec!["bug", "dette", "area:broker", "chore"]
    );
    assert_eq!(
        gh_requested_labels(&gh(&[
            "issue",
            "edit",
            "7",
            "--add-label",
            "bug",
            "--remove-label",
            "stale",
        ])),
        vec!["bug", "stale"]
    );
}

/// `--label` on a listing is a filter: an unknown name returns nothing
/// rather than failing, so refusing it would break a working read.
#[test]
fn a_label_filter_on_a_listing_is_not_a_label_to_resolve() {
    assert!(gh_requested_labels(&gh(&["issue", "list", "--label", "dette"])).is_empty());
    assert!(gh_requested_labels(&gh(&["label", "create", "dette"])).is_empty());
}

/// The identity has to come from the command line, and a create whose
/// result could not be named afterwards must say so rather than be planned
/// against something that does not identify it.
#[test]
fn a_create_is_planned_from_its_identity_or_declared_unplannable() {
    let tmp = tempfile::tempdir().unwrap();
    assert_eq!(
        plan_github_create(&gh(&["issue", "create", "--title", "a bug"]), tmp.path()),
        CreatePlanning::Planned(issue_plan("a bug", None))
    );
    assert_eq!(
        plan_github_create(&gh(&["issue", "create", "--body", "b"]), tmp.path()),
        CreatePlanning::Unplannable {
            reason: "issue_create_without_an_explicit_title"
        }
    );
    assert_eq!(
        plan_github_create(
            &gh(&["pr", "create", "--title", "t", "--head", "topic"]),
            tmp.path()
        ),
        CreatePlanning::Planned(CreatePlan {
            collection: "pr".into(),
            identity_field: "headRefName".into(),
            identity: "topic".into(),
            watermark: None,
        })
    );
    assert_eq!(
        plan_github_create(&gh(&["issue", "comment", "7", "--body", "b"]), tmp.path()),
        CreatePlanning::NotApplicable
    );
}

/// `gh` prints the new resource's URL once the API call has returned, so a
/// URL on stdout survives a later non-zero exit as proof. A URL for some
/// other repository proves nothing about this one.
#[test]
fn only_a_url_under_the_asserted_repository_counts_as_a_created_resource() {
    assert_eq!(
        created_resource_url(
            "https://github.com/Schiste/Aethyme/issues/184\n",
            "github.com/schiste/aethyme"
        )
        .as_deref(),
        Some("https://github.com/Schiste/Aethyme/issues/184")
    );
    assert_eq!(
        created_resource_url(
            "https://github.com/other/repo/issues/9\n",
            "schiste/aethyme"
        ),
        None
    );
    assert_eq!(
        created_resource_url("could not add label: dette not found\n", "schiste/aethyme"),
        None
    );
    assert_eq!(
        created_resource_url_if_complete(
            "https://github.com/schiste/aethyme/issues/184\n",
            "schiste/aethyme",
            true,
        ),
        None,
        "a URL in a truncated prefix is not complete create evidence"
    );
}

#[test]
fn truncated_github_listing_is_not_parsed_even_when_the_prefix_is_valid_json() {
    let prefix = br#"[{"number":1}]"#;
    assert!(parse_github_listing(prefix, true).is_none());
    assert_eq!(parse_github_listing(prefix, false).unwrap().len(), 1);
}

/// The watermark is what separates the resource this run created from one
/// that merely carries the same title.
#[test]
fn only_a_number_above_the_watermark_proves_this_run_created_it() {
    let plan = issue_plan("a bug", Some(10));
    let (status, evidence) =
        classify_create_observation(&plan, 10, &listed(&[(11, "a bug"), (9, "older")]));
    assert_eq!(status, OperationStatus::Succeeded);
    assert_eq!(evidence["classification"], "succeeded");
    assert_eq!(evidence["number"], 11);

    // Same title, but it predates the command: this run created nothing.
    let (status, evidence) =
        classify_create_observation(&plan, 10, &listed(&[(9, "a bug"), (8, "older")]));
    assert_eq!(status, OperationStatus::Failed);
    assert_eq!(evidence["classification"], "failed");
}

/// A page that never reached back to the watermark leaves a gap the create
/// could be hiding in, and a wrong "failed" is what makes a blind retry
/// look safe (#184).
#[test]
fn a_listing_that_stops_above_the_watermark_stays_unknown() {
    let plan = issue_plan("a bug", Some(10));
    let full: Vec<(i64, &str)> = (0..CREATE_OBSERVATION_LIMIT)
        .map(|index| (200 - index as i64, "unrelated"))
        .collect();
    let (status, evidence) = classify_create_observation(&plan, 10, &listed(&full));
    assert_eq!(status, OperationStatus::OutcomeUnknown);
    assert_eq!(
        evidence["reason"],
        "post_create_listing_did_not_reach_the_watermark"
    );

    // One entry short of a full page is a listing that ran out, not one
    // that was truncated, so it does prove absence.
    let (status, _) = classify_create_observation(&plan, 10, &listed(&full[1..]));
    assert_eq!(status, OperationStatus::Failed);
}

fn gh_args(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_string()).collect()
}

/// The 2026-10-03 report: GitHub refused `pr update-branch` for a
/// conflict, the PR head never moved, and the repository was write-blocked
/// anyway. A definitive refusal of the command's only mutation is failed.
#[test]
fn a_github_refusal_of_the_only_mutation_is_failed() {
    let refusal = classify_github_refusal(
        &gh_args(&["pr", "update-branch", "506"]),
        Some(1),
        b"X Cannot update PR branch due to conflicts\n",
    )
    .expect("a conflict refusal is definitive");
    assert_eq!(refusal["failure_class"], "github_refused");
    assert_eq!(
        refusal["evidence"]["message"],
        "Cannot update PR branch due to conflicts"
    );

    let refusal = classify_github_refusal(
        &gh_args(&["api", "-X", "PATCH", "repos/o/r/pulls/1", "-f", "base=x"]),
        Some(1),
        b"gh: Validation Failed (HTTP 422)\n",
    )
    .expect("a 422 on a single request is definitive");
    assert_eq!(refusal["evidence"]["http_status"], 422);

    assert!(
        classify_github_refusal(
            &gh_args(&["pr", "merge", "7", "--squash"]),
            Some(1),
            b"X Pull request #7 is not mergeable: the merge commit cannot be cleanly created.\n",
        )
        .is_some()
    );
    assert!(
        classify_github_refusal(
            &gh_args(&["pr", "update-branch", "7"]),
            Some(1),
            b"HTTP 422: Validation Failed (https://api.github.com/graphql)\n",
        )
        .is_some()
    );
}

/// #549: GitHub refused to enable auto-merge on a repository where it is
/// disabled. The PR never changed, yet the write was recorded as unknown.
#[test]
fn a_graphql_refusal_of_the_commands_own_mutation_is_failed() {
    let refusal = classify_github_refusal(
        &gh_args(&["pr", "merge", "12", "--squash", "--auto"]),
        Some(1),
        b"GraphQL: Auto merge is not allowed for this repository (enablePullRequestAutoMerge)\n",
    )
    .expect("a GraphQL refusal of pr merge's own mutation is definitive");
    assert_eq!(refusal["failure_class"], "github_refused");
    assert_eq!(
        refusal["evidence"]["graphql_mutation"],
        "enablePullRequestAutoMerge"
    );
    assert!(
        refusal["evidence"]["message"]
            .as_str()
            .unwrap()
            .contains("Auto merge is not allowed")
    );
    assert!(
        classify_github_refusal(
            &gh_args(&["pr", "merge", "12", "--merge"]),
            Some(1),
            b"GraphQL: Merge commits are not allowed on this repository. (mergePullRequest)\n",
        )
        .is_some()
    );

    // A server failure reported through GraphQL may still have run.
    assert!(
            classify_github_refusal(
                &gh_args(&["pr", "merge", "12", "--squash"]),
                Some(1),
                b"GraphQL: Something went wrong while executing your query. This may be the result of a timeout (mergePullRequest)\n",
            )
            .is_none()
        );
    // An error naming some other mutation is not this command's refusal.
    assert!(
            classify_github_refusal(
                &gh_args(&["pr", "update-branch", "12"]),
                Some(1),
                b"GraphQL: Auto merge is not allowed for this repository (enablePullRequestAutoMerge)\n",
            )
            .is_none()
        );
    // A command not known to send a single mutation stays unknown.
    assert!(
        classify_github_refusal(
            &gh_args(&["pr", "edit", "12", "--add-label", "x"]),
            Some(1),
            b"GraphQL: Could not resolve to a node (addLabelsToLabelable)\n",
        )
        .is_none()
    );
}

/// Ambiguity stays unknown: a transport error, a 5xx, a killed process, a
/// paginated or multi-step command, or a message nobody listed could all
/// sit next to a write that landed.
#[test]
fn an_ambiguous_github_failure_is_not_a_refusal() {
    let update = gh_args(&["pr", "update-branch", "506"]);
    let conflict: &[u8] = b"X Cannot update PR branch due to conflicts\n";
    // Killed by a signal: no exit code at all.
    assert!(classify_github_refusal(&update, None, conflict).is_none());
    // Any other exit status is not gh's ordinary refusal.
    assert!(classify_github_refusal(&update, Some(2), conflict).is_none());
    // Network trouble says nothing about the server's answer.
    assert!(
        classify_github_refusal(
            &update,
            Some(1),
            b"Post \"https://api.github.com/graphql\": read: connection reset by peer\n",
        )
        .is_none()
    );
    // A 5xx is not a rejection, even next to a refusal-looking message.
    assert!(
        classify_github_refusal(
            &update,
            Some(1),
            b"HTTP 502: Bad Gateway (https://api.github.com/graphql)\nHTTP 422: x (y)\n",
        )
        .is_none()
    );
    // A refusal message only counts for the command it describes.
    assert!(classify_github_refusal(&gh_args(&["pr", "edit", "506"]), Some(1), conflict).is_none());
    // A multi-step command may have applied an earlier step.
    assert!(
        classify_github_refusal(
            &gh_args(&["pr", "create", "--title", "t"]),
            Some(1),
            b"HTTP 422: Validation Failed (https://api.github.com/graphql)\n",
        )
        .is_none()
    );
    assert!(
        classify_github_refusal(
            &gh_args(&["api", "--paginate", "-X", "POST", "repos/o/r/x"]),
            Some(1),
            b"gh: Validation Failed (HTTP 422)\n",
        )
        .is_none()
    );
    // Rate limiting and request timeouts are not listed rejections.
    assert!(
        classify_github_refusal(
            &gh_args(&["api", "-X", "POST", "repos/o/r/x"]),
            Some(1),
            b"gh: Too Many Requests (HTTP 429)\n",
        )
        .is_none()
    );
}

#[test]
fn truncated_github_stderr_cannot_prove_a_refusal() {
    let args = gh_args(&["pr", "update-branch", "506"]);
    let refusal = b"X Cannot update PR branch due to conflicts\n";
    assert!(classify_github_refusal(&args, Some(1), refusal).is_some());
    assert!(classify_github_refusal_if_complete(&args, Some(1), refusal, true).is_none());
}

/// A create nobody could recognise afterwards is unknown, not failed.
#[test]
fn an_unplannable_create_and_a_missing_watermark_both_stay_unknown() {
    let tmp = tempfile::tempdir().unwrap();
    let (status, value) = reconcile_failed_github_create(
        tmp.path(),
        "o/r",
        &CreatePlanning::Unplannable {
            reason: "issue_create_without_an_explicit_title",
        },
        b"",
    )
    .unwrap();
    assert_eq!(status, OperationStatus::OutcomeUnknown);
    assert_eq!(value["evidence"]["reason"], "create_plan_unavailable");

    let (status, value) = reconcile_failed_github_create(
        tmp.path(),
        "o/r",
        &CreatePlanning::Planned(issue_plan("a bug", None)),
        b"",
    )
    .unwrap();
    assert_eq!(status, OperationStatus::OutcomeUnknown);
    assert_eq!(
        value["evidence"]["reason"],
        "pre_create_number_watermark_unavailable"
    );
}

/// Nothing to reconcile for a command that creates nothing: the caller's
/// existing conservative fallback still applies.
#[test]
fn a_command_that_creates_nothing_is_left_to_the_conservative_fallback() {
    let tmp = tempfile::tempdir().unwrap();
    assert!(
        reconcile_failed_github_create(
            tmp.path(),
            "o/r",
            &CreatePlanning::NotApplicable,
            b"whatever",
        )
        .is_none()
    );
}

/// The scope must come from the command line alone: it decides which lock
/// to queue for, so it has to be known before the operation queues (#181).
#[test]
fn comment_and_review_writes_resolve_to_a_per_resource_scope() {
    assert_eq!(
        scope(&["pr", "comment", "7", "--body", "hi"]).as_deref(),
        Some("pull/7/comments")
    );
    assert_eq!(
        scope(&["issue", "comment", "12", "--body", "hi"]).as_deref(),
        Some("issue/12/comments")
    );
    assert_eq!(
        scope(&["pr", "review", "7", "--approve"]).as_deref(),
        Some("pull/7/reviews")
    );
    assert_eq!(
        scope(&["api", "repos/o/r/pulls/7/reviews", "--method", "POST"]).as_deref(),
        Some("pull/7/reviews")
    );
    assert_eq!(
        scope(&["api", "repos/o/r/issues/12/comments", "-f", "body=hi"]).as_deref(),
        Some("issue/12/comments")
    );

    let reply = review_thread_api(
        crate::gh_ref_guard::REVIEW_THREAD_REPLY_QUERY,
        "PRRT_kwDOabc",
        Some("Thanks"),
    );
    let resolve = review_thread_api(
        crate::gh_ref_guard::REVIEW_THREAD_RESOLVE_QUERY,
        "PRRT_kwDOabc",
        None,
    );
    let other_thread = review_thread_api(
        crate::gh_ref_guard::REVIEW_THREAD_RESOLVE_QUERY,
        "PRRT_kwDOdef",
        None,
    );
    let lookup = review_thread_api(
        crate::gh_ref_guard::REVIEW_THREAD_LOOKUP_QUERY,
        "PRRT_kwDOabc",
        None,
    );
    let reply_scope = resource_lock_scope(OperationProvider::Github, &reply);
    assert!(
        reply_scope
            .as_deref()
            .is_some_and(|scope| scope.starts_with("pull/review-thread/")),
        "review-thread GraphQL writes need a thread-specific lock"
    );
    assert_eq!(
        resource_lock_scope(OperationProvider::Github, &resolve),
        reply_scope,
        "reply and resolve on one thread must serialize together"
    );
    assert_ne!(
        resource_lock_scope(OperationProvider::Github, &other_thread),
        resource_lock_scope(OperationProvider::Github, &reply),
        "different threads may proceed independently"
    );
    assert_eq!(
        resource_lock_scope(
            OperationProvider::Github,
            &review_thread_api(
                "mutation { createRef(input: {}) { ref { id } } }",
                "PRRT_kwDOabc",
                None
            )
        ),
        None,
        "unknown GraphQL mutations must keep the repository-wide lock"
    );
    assert_eq!(
        resource_lock_scope(OperationProvider::Github, &lookup),
        None,
        "the verified target lookup is read-only and does not need a write lock"
    );
}

#[test]
fn exact_sub_issue_changes_share_one_issue_lock() {
    assert_eq!(
        scope(&[
            "api",
            "-X",
            "POST",
            "repos/o/r/issues/7/sub_issues",
            "-F",
            "sub_issue_id=9"
        ])
        .as_deref(),
        Some("issues/sub-issues")
    );
    assert_eq!(
        scope(&[
            "api",
            "-X",
            "DELETE",
            "repos/o/r/issues/8/sub_issue",
            "-F",
            "sub_issue_id=9"
        ])
        .as_deref(),
        Some("issues/sub-issues")
    );
    assert_eq!(
        scope(&[
            "api",
            "-X",
            "POST",
            "repos/o/r/issues/7/sub_issues",
            "-F",
            "sub_issue_id=9",
            "-F",
            "replace_parent=true"
        ]),
        None
    );
    assert_eq!(
        scope(&["api", "-X", "DELETE", "repos/o/r/git/refs/heads/main"]),
        None
    );
}

/// A flag's value is not an operand. `--method POST` in front of the path
/// must not make `POST` the resource.
#[test]
fn a_flag_value_is_never_read_as_the_resource() {
    assert_eq!(
        scope(&["api", "--method", "POST", "repos/o/r/pulls/7/reviews"]).as_deref(),
        Some("pull/7/reviews")
    );
    assert_eq!(
        scope(&["pr", "comment", "--body", "9", "7"]).as_deref(),
        Some("pull/7/comments")
    );
}

/// Everything not provably ref-free keeps the repository lock. These are
/// the cases that must NOT narrow: a merge moves a ref, a protection
/// change is a repository setting, and a selector this cannot resolve
/// without asking the provider is not a resource it may assume.
#[test]
fn anything_not_provably_resource_scoped_stays_repository_wide() {
    assert_eq!(scope(&["pr", "merge", "7"]), None);
    assert_eq!(scope(&["pr", "create", "--title", "x"]), None);
    assert_eq!(scope(&["issue", "create"]), None);
    assert_eq!(
        scope(&[
            "api",
            "repos/o/r/branches/main/protection",
            "--method",
            "PUT"
        ]),
        None
    );
    // A URL or branch selector, not a number.
    assert_eq!(
        scope(&["pr", "comment", "https://github.com/o/r/pull/7"]),
        None
    );
    // Deeper than the collection endpoint: a reaction, not the thread.
    assert_eq!(
        scope(&[
            "api",
            "repos/o/r/issues/comments/99/reactions",
            "--method",
            "POST"
        ]),
        None
    );
    // A different provider never narrows.
    assert_eq!(
        resource_lock_scope(OperationProvider::Git, &gh(&["push", "origin", "main"])),
        None
    );
}

/// `pr edit <n>` and `pr ready <n>` change one pull request and no ref, so two
/// pull requests take two lanes; a base change, or a selector that is not the
/// first operand, keeps the repository lane.
#[test]
fn pull_request_edits_take_their_own_lane_only_when_the_number_is_certain() {
    assert_eq!(
        scope(&["pr", "edit", "7", "--title", "x"]).as_deref(),
        Some("pull/7")
    );
    assert_eq!(scope(&["pr", "ready", "7"]).as_deref(), Some("pull/7"));
    assert_eq!(
        scope(&["pr", "ready", "7", "--undo"]).as_deref(),
        Some("pull/7")
    );
    let repo = "github.com/o/r";
    assert_ne!(
        coordination_lock_key(repo, scope(&["pr", "edit", "7"]).as_deref()),
        coordination_lock_key(repo, scope(&["pr", "edit", "8"]).as_deref()),
        "edits of two pull requests must not share a lock"
    );
    assert!(!git_scopes::scopes_conflict(
        OperationProvider::Github,
        Some("pull/7"),
        Some("pull/8")
    ));
    for wide in [
        &["pr", "edit", "7", "--base", "release"][..],
        &["pr", "edit", "7", "--base=release"],
        &["pr", "edit", "7", "-Brelease"],
        &["pr", "edit", "--title", "5", "6"],
        &["pr", "edit"],
        &["pr", "edit", "+7"],
        &["pr", "edit", "07"],
        &["pr", "edit", "agent/branch"],
        &["pr", "edit", "https://github.com/o/r/pull/7"],
        &["pr", "ready"],
        &["pr", "create", "--head", "agent/a", "--title", "t"],
    ] {
        assert_eq!(scope(wide), None, "{wide:?}");
    }
    // The journaled spelling recomputes to the same lane after a restart, so a
    // running edit is never mistaken for a repository-wide write.
    let stored: Vec<String> = serde_json::from_str(
        &redacted_command(
            OperationProvider::Github,
            &gh(&["pr", "edit", "7", "--body", "private", "--title", "t"]),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        resource_lock_scope(OperationProvider::Github, &stored[1..]).as_deref(),
        Some("pull/7")
    );
}

/// Repository-wide operations keep the bare canonical key, so #166's
/// "one repository, one lock" is untouched for anything touching a ref.
#[test]
fn lock_keys_separate_resources_without_fragmenting_the_repository() {
    let repo = "github.com/o/r";
    assert_eq!(coordination_lock_key(repo, None), repo);
    assert_ne!(
        coordination_lock_key(repo, Some("pull/7/comments")),
        coordination_lock_key(repo, None)
    );
    assert_ne!(
        coordination_lock_key(repo, Some("pull/7/comments")),
        coordination_lock_key(repo, Some("pull/9/comments")),
    );
    assert_eq!(
        coordination_lock_key(repo, Some("pull/7/comments")),
        coordination_lock_key(repo, Some("pull/7/comments")),
    );
    // The host key validator rejects credential and URL syntax; the
    // separator must survive it.
    assert!(!coordination_lock_key(repo, Some("pull/7/comments")).contains('#'));
}
use super::*;

/// #179's security finding. The coordinated write performs the remote
/// mutation; the pre-push dry run beside it decides whether that mutation
/// is allowed. They must be the same binary, and comparing the *program*
/// rather than the name is the whole assertion -- both spell "git", and
/// only one of them is the one the probe accepted.
#[test]
fn a_coordinated_git_operation_spawns_the_probed_binary() {
    assert_eq!(
        provider_command(OperationProvider::Git).get_program(),
        crate::git::git_command().get_program(),
        "the coordinated write must spawn the binary the dry run verified"
    );

    // The equality above holds trivially if both sides are the bare name
    // `git`, which is exactly what `git_command` falls back to when no
    // candidate probes clean. Where a candidate did, the probe resolved an
    // absolute path, and a regression to `Command::new("git")` becomes
    // visible rather than equal by coincidence.
    if matches!(
        crate::git::git_output_trust(),
        crate::git::GitOutputTrust::Undecorated { .. }
    ) {
        let program = provider_command(OperationProvider::Git);
        assert!(
            Path::new(program.get_program()).is_absolute(),
            "an accepted git resolves to a path, not to whatever PATH offers next: {:?}",
            program.get_program()
        );
    } else {
        eprintln!("no git on PATH probed clean; only the equality was checked");
    }

    // `gh` is resolved once to an absolute path, so the PATH a caller
    // hands the child never chooses the binary (#393).
    assert!(
        Path::new(provider_command(OperationProvider::Github).get_program()).is_absolute(),
        "gh runs by absolute path: {:?}",
        provider_command(OperationProvider::Github).get_program()
    );
}

#[test]
fn gh_is_trusted_only_from_fixed_directories_and_safe_files() {
    use std::os::unix::fs::PermissionsExt as _;
    // Release resolution never consults PATH.
    assert_eq!(
        gh_search_dirs(false),
        TRUSTED_TOOL_DIRS
            .iter()
            .map(PathBuf::from)
            .collect::<Vec<_>>()
    );
    let dir = tempfile::tempdir().unwrap();
    let gh = dir.path().join("gh");
    std::fs::write(&gh, "#!/bin/sh\n").unwrap();
    for (mode, trusted) in [
        (0o755, true),
        (0o775, false),
        (0o757, false),
        (0o644, false),
    ] {
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(
            trusted_tool("gh", &[dir.path().to_path_buf()]).is_some(),
            trusted,
            "mode {mode:o}"
        );
    }
}

#[test]
fn wait_durations_read_naturally() {
    assert_eq!(humanize_duration(9), "9s");
    assert_eq!(humanize_duration(59), "59s");
    assert_eq!(humanize_duration(1_688), "28m 8s");
}

fn liveness_operation(
    status: OperationStatus,
    heartbeat_age_ms: i64,
    progress_age_ms: i64,
) -> CoordinatedOperation {
    let now = unix_now_ms();
    CoordinatedOperation {
        id: 1,
        session_id: 2,
        provider: OperationProvider::Git,
        repository: "owner/repo".into(),
        scope: "repository".into(),
        effect: OperationEffect::Write,
        status,
        authorization_reason: Some("test".into()),
        command_json: "[\"git\",\"push\"]".into(),
        pid: 3,
        exit_code: None,
        details_json: Some(
            json!({
                "operation_liveness": {
                    "phase": "quality",
                    "progress": "gate 3 of 7",
                    "heartbeat_at": now - heartbeat_age_ms,
                    "progress_at": now - progress_age_ms,
                }
            })
            .to_string(),
        ),
        created_at: now,
        updated_at: now,
        finished_at: None,
        host_operation_id: None,
        identity_provenance: OperationIdentityProvenance::VerifiedCanonical,
        agent_provenance: None,
    }
}

#[test]
fn operation_liveness_distinguishes_active_progress_and_dead_heartbeat() {
    assert_eq!(
        operation_liveness_view(&liveness_operation(OperationStatus::Running, 5_000, 5_000,)).state,
        "active"
    );
    assert_eq!(
        operation_liveness_view(&liveness_operation(OperationStatus::Running, 5_000, 61_000,))
            .state,
        "progress_stale"
    );
    assert_eq!(
        operation_liveness_view(&liveness_operation(OperationStatus::Running, 31_000, 5_000,))
            .state,
        "heartbeat_stale"
    );
}

#[test]
fn progress_file_accepts_json_and_plain_text_events() {
    let file = tempfile::NamedTempFile::new().unwrap();
    append_progress_event(file.path(), "gate 2 of 7", Some("quality"));
    std::fs::OpenOptions::new()
        .append(true)
        .open(file.path())
        .unwrap()
        .write_all(b"gate 3 of 7\n")
        .unwrap();
    let state = Arc::new(Mutex::new(OperationHeartbeatState {
        phase: "starting".into(),
        progress: "none".into(),
        last_progress_at: 0,
        output_bytes: 0,
    }));
    let mut consumed = 0;
    consume_progress_file(file.path(), &mut consumed, &state);
    let state = state.lock().unwrap();
    assert_eq!(state.phase, "quality");
    assert_eq!(state.progress, "gate 3 of 7");
    assert!(state.last_progress_at > 0);
}

/// Issue #138: a blocked caller saw nothing at all, so a long hold was
/// indistinguishable from a dead command and got re-issued.
#[test]
fn a_contended_lock_names_the_operation_holding_it() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("broker.db");
    // Open once so the schema exists, then seed the owning session directly.
    drop(crate::BrokerStore::open(&db).unwrap());
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "INSERT INTO sessions (
                 id, worktree_path, branch, origin, status,
                 created_at, updated_at, last_activity_at
             ) VALUES (37, '/repo/one', 'agent/one', 'adopted', 'active', 1, 1, 1);",
    )
    .unwrap();
    drop(conn);
    let mut store = crate::BrokerStore::open(&db).unwrap();
    // Running reads and another provider do not own the Git common lane.
    for (provider, effect) in [
        (OperationProvider::Git, OperationEffect::Read),
        (OperationProvider::Github, OperationEffect::Write),
    ] {
        let unrelated = store
            .create_coordinated_operation(&crate::NewCoordinatedOperation {
                session_id: 37,
                provider,
                repository: "owner/repo".into(),
                scope: "unrelated".into(),
                effect,
                authorization_reason: Some("test unrelated running command".into()),
                command_json: "[]".into(),
                pid: std::process::id() as i64,
                host_operation_id: None,
                identity_provenance: crate::OperationIdentityProvenance::VerifiedCanonical,
            })
            .unwrap();
        store
            .transition_coordinated_operation(unrelated.id, OperationStatus::Running, None, None)
            .unwrap();
        if effect == OperationEffect::Read {
            assert!(
                lock_holder_info(&mut store, "owner/repo")
                    .operation_id
                    .is_none()
            );
        }
        let holder = lock_holder_info_for_domain(
            &mut store,
            "owner/repo",
            None,
            false,
            Some(OperationProvider::Git),
        );
        assert!(
            holder.operation_id.is_none(),
            "unrelated operation is not the Git lock holder"
        );
    }
    let created = store
        .create_coordinated_operation(&crate::NewCoordinatedOperation {
            session_id: 37,
            provider: OperationProvider::Git,
            repository: "owner/repo".into(),
            scope: "refs/heads/feature".into(),
            effect: OperationEffect::Write,
            authorization_reason: Some("test".into()),
            command_json: "[\"push\"]".into(),
            pid: std::process::id() as i64,
            host_operation_id: None,
            identity_provenance: crate::OperationIdentityProvenance::VerifiedCanonical,
        })
        .unwrap();
    store
        .transition_coordinated_operation(created.id, OperationStatus::Running, None, None)
        .unwrap();

    let described = lock_holder_info_for_domain(
        &mut store,
        "owner/repo",
        None,
        false,
        Some(OperationProvider::Git),
    )
    .description;
    assert!(
        described.contains(&format!("operation {}", created.id))
            && described.contains("session 37")
            && described.contains("refs/heads/feature"),
        "the notice must identify the holder: {described}"
    );

    // A repository with nothing running must not claim a phantom holder.
    let other = lock_holder_info(&mut store, "owner/elsewhere").description;
    assert!(
        other.contains("holder not identified"),
        "an unidentified holder must remain unknown: {other}"
    );
}

fn args(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).into()).collect()
}

/// A repository with one commit on `main`, a tag, and a GitHub remote.
fn push_fixture() -> (tempfile::TempDir, crate::ResolvedRemoteTarget) {
    let tmp = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(tmp.path())
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
    };
    run(&["init", "-q", "-b", "main"]);
    std::fs::write(tmp.path().join("a.txt"), "a\n").unwrap();
    run(&["add", "-A"]);
    run(&["commit", "-qm", "init"]);
    run(&["tag", "v1.0.0"]);
    // A real local remote: planning queries pre-push SHAs, so the remote
    // must be reachable for the plan to resolve.
    let bare = tmp.path().join("remote.git");
    let init = std::process::Command::new("git")
        .args(["init", "-q", "--bare"])
        .arg(&bare)
        .output()
        .unwrap();
    assert!(init.status.success());
    run(&["remote", "add", "origin", bare.to_str().unwrap()]);
    let repo = crate::GitRepo::discover(tmp.path()).unwrap();
    let target = repo.resolve_remote_target("origin", None).unwrap();
    (tmp, target)
}

/// A timed-out push is proven succeeded only through the verified push
/// endpoint of the repository it recorded. Once the remote's URL points at
/// another repository, even one that holds the same commit, the read proves
/// nothing and the outcome stays unknown.
#[test]
fn a_timed_out_push_is_proven_only_against_its_recorded_repository() {
    let (tmp, target) = push_fixture();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(tmp.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    git(&["push", "-q", "origin", "main"]);
    let head = git(&["rev-parse", "HEAD"]);
    let planning = PushPlanning::Planned(ExactPushPlan {
        remote: "origin".into(),
        destinations: vec![ExactPushDestination {
            destination_ref: "refs/heads/main".into(),
            pre_push_sha: None,
            proposed_sha: head,
        }],
    });
    let repo = crate::GitRepo::discover(tmp.path()).unwrap();
    let (outcome, proof) = observe_timed_out_push(&repo, &target.coordination_key, &planning)
        .expect("the recorded endpoint answers");
    assert_eq!(outcome, Some("succeeded"));
    assert_eq!(proof["evidence"]["source"], "post_timeout_remote_read");

    let elsewhere = tmp.path().join("elsewhere.git");
    git(&["init", "-q", "--bare", elsewhere.to_str().unwrap()]);
    git(&["push", "-q", elsewhere.to_str().unwrap(), "main"]);
    git(&["remote", "set-url", "origin", elsewhere.to_str().unwrap()]);
    let repo = crate::GitRepo::discover(tmp.path()).unwrap();
    assert!(
        observe_timed_out_push(&repo, &target.coordination_key, &planning).is_none(),
        "a remote that no longer resolves to the recorded repository proves nothing"
    );
}

/// A timeout is `failed` only when the verified read finds the old value
/// *and* the trace shows Git still inside its hook; `succeeded` needs only the
/// proposed commit; anything else stays unknown.
#[test]
fn a_timed_out_push_settles_only_on_combined_evidence() {
    assert_eq!(
        settle_timed_out_push(Some(Some("succeeded")), false),
        Some(OperationStatus::Succeeded)
    );
    assert_eq!(
        settle_timed_out_push(Some(Some("failed")), true),
        Some(OperationStatus::Failed)
    );
    assert_eq!(settle_timed_out_push(Some(Some("failed")), false), None);
    assert_eq!(settle_timed_out_push(None, true), None);
    assert_eq!(settle_timed_out_push(Some(None), true), None);
}

/// An unknown session push still at its old value is settled `failed` only
/// once it ended long enough ago *and* its recorded provider is gone; a
/// provider still alive (one a dead broker left orphaned keeps pushing with
/// no deadline) keeps it unknown however old it is. `succeeded` needs only
/// the proposed commit.
#[test]
fn an_unknown_session_push_settles_failed_only_with_its_provider_gone() {
    let old = UNKNOWN_PUSH_SETTLE_AGE_MS;
    assert_eq!(
        settle_unknown_session_push(Some("failed"), old, || true),
        Ok(OperationStatus::ReconciledFailed)
    );
    assert_eq!(
        settle_unknown_session_push(Some("failed"), old, || false),
        Err("unknown_push_auto_reconcile_provider_not_proven_gone")
    );
    assert_eq!(
        settle_unknown_session_push(Some("failed"), old - 1, || true),
        Err("unknown_push_auto_reconcile_left_unknown")
    );
    assert_eq!(
        settle_unknown_session_push(Some("succeeded"), 0, || false),
        Ok(OperationStatus::ReconciledSucceeded)
    );
    assert_eq!(
        settle_unknown_session_push(None, old, || true),
        Err("unknown_push_auto_reconcile_left_unknown")
    );
}

/// The recorded provider is proven gone only by its identity: a live
/// process (this test itself) is not gone, nor is a row that recorded no
/// provider or one without a start token; a provider that led its own group
/// and was reaped is.
#[cfg(unix)]
#[test]
fn a_recorded_provider_is_gone_only_when_proven_by_its_identity() {
    use crate::file_lock::artifact_use::ProcessStartIdentity;
    use std::os::unix::process::CommandExt as _;

    let details = |identity: &ProcessStartIdentity| json!({ "provider_process": identity });
    // SAFETY: getpgrp only reads this process's group.
    let own_group = unsafe { libc::getpgrp() };
    let alive = ProcessStartIdentity::capture(std::process::id() as i32, own_group).unwrap();
    assert!(
        !recorded_provider_gone(&details(&alive)),
        "a provider that is still running is not gone"
    );
    assert!(!recorded_provider_gone(&json!({})), "nothing recorded");
    let mut tokenless = alive.clone();
    tokenless.start_time = None;
    assert!(
        !recorded_provider_gone(&details(&tokenless)),
        "an identity without a start token proves nothing"
    );

    let mut child = Command::new("sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = child.id() as i32;
    let ended = ProcessStartIdentity::capture(pid, pid).unwrap();
    assert!(
        !recorded_provider_gone(&details(&ended)),
        "a provider still running in its own group is not gone"
    );
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(
        crate::bounded_output::process_gone_within(pid, Duration::from_secs(5)),
        "the reaped provider is absent"
    );
    assert!(
        recorded_provider_gone(&details(&ended)),
        "a reaped provider whose group is empty is gone"
    );
}

#[test]
fn only_head_relative_push_sources_are_worktree_relative() {
    let argv = |items: &[&str]| {
        items
            .iter()
            .map(|item| item.to_string())
            .collect::<Vec<_>>()
    };

    // `HEAD` and its relatives mean something different in each worktree.
    for source in [
        "HEAD:refs/heads/x",
        "HEAD",
        "+HEAD:refs/heads/x",
        "HEAD~1:refs/heads/x",
        "@",
        "@{u}",
    ] {
        let args = argv(&["push", "origin", source]);
        assert_eq!(
            worktree_relative_push_sources(&args),
            vec![source.to_string()],
            "{source} should be recognised as worktree-relative"
        );
    }

    // Refs under `refs/` are shared by every worktree, so a branch name
    // resolves identically wherever the command runs. Refusing these would
    // block safe pushes without catching anything.
    for source in [
        "main:refs/heads/x",
        "refs/heads/main:refs/heads/x",
        "deadbeef:refs/heads/x",
    ] {
        let args = argv(&["push", "origin", source]);
        assert!(
            worktree_relative_push_sources(&args).is_empty(),
            "{source} is shared across worktrees and must be allowed"
        );
    }

    // Options are not refspecs.
    let args = argv(&[
        "push",
        "--force-with-lease=refs/heads/x:abc",
        "origin",
        "abc:refs/heads/x",
    ]);
    assert!(worktree_relative_push_sources(&args).is_empty());

    // Anything that is not a push is none of this function's business.
    let args = argv(&["log", "HEAD"]);
    assert!(worktree_relative_push_sources(&args).is_empty());
}

#[test]
fn containment_survives_a_symlinked_temporary_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("worktree");
    std::fs::create_dir_all(root.join("nested/deeper")).unwrap();

    assert!(is_within(&root, &root), "a worktree contains itself");
    assert!(is_within(&root.join("nested/deeper"), &root));
    assert!(
        !is_within(tmp.path(), &root),
        "the parent is not inside the worktree"
    );

    let sibling = tmp.path().join("elsewhere");
    std::fs::create_dir_all(&sibling).unwrap();
    assert!(!is_within(&sibling, &root), "a sibling checkout is outside");
}

fn planned_destinations(
    tmp: &tempfile::TempDir,
    target: &crate::ResolvedRemoteTarget,
    argv: &[&str],
) -> Vec<String> {
    match plan_exact_push(tmp.path(), &args(argv), Some(target)) {
        PushPlanning::Planned(plan) => plan
            .destinations
            .iter()
            .map(|d| d.destination_ref.clone())
            .collect(),
        other => panic!("expected a plan for {argv:?}, got {other:?}"),
    }
}

/// A push written without an explicit `src:dst` must still be planable:
/// an unplanned push cannot be classified from remote evidence, so any
/// failure of it write-blocks the repository (issue #131).
#[test]
fn implicit_push_refspecs_resolve_to_their_destination_ref() {
    let (tmp, target) = push_fixture();
    assert_eq!(
        planned_destinations(&tmp, &target, &["push", "-u", "origin", "HEAD"]),
        vec!["refs/heads/main"],
        "`push -u origin HEAD` pushes the current branch"
    );
    assert_eq!(
        planned_destinations(&tmp, &target, &["push", "origin", "main"]),
        vec!["refs/heads/main"],
        "a bare branch name pushes to the same branch"
    );
    assert_eq!(
        planned_destinations(&tmp, &target, &["push", "origin", "refs/tags/v1.0.0"]),
        vec!["refs/tags/v1.0.0"],
        "a fully qualified tag ref pushes to itself"
    );
    // An explicit refspec keeps working unchanged.
    assert_eq!(
        planned_destinations(&tmp, &target, &["push", "origin", "HEAD:refs/heads/main"]),
        vec!["refs/heads/main"]
    );
}

/// The case from issue #131: a local pre-push hook rejects the push, so no
/// ref moved. With the refspec planable, remote evidence proves the write
/// failed, which must classify as `failed` — not as an unknown outcome that
/// write-blocks the repository.
#[test]
fn a_push_that_moved_no_ref_classifies_as_failed() {
    let (tmp, target) = push_fixture();
    for argv in [
        vec!["push", "-u", "origin", "HEAD"],
        vec!["push", "origin", "main"],
        vec!["push", "origin", "refs/tags/v1.0.0"],
    ] {
        let planning = plan_exact_push(tmp.path(), &args(&argv), Some(&target));
        let (status, value) =
            reconcile_failed_push(tmp.path(), &planning, None).expect("a planned push reconciles");
        assert_eq!(
            status,
            OperationStatus::Failed,
            "{argv:?} moved no ref and must classify as failed, got {value}"
        );
        assert_eq!(value["evidence"]["classification"], "failed", "{argv:?}");
    }
}

/// Resolution must stay conservative: anything that is not exactly one
/// local ref still refuses to plan rather than inventing a destination.
#[test]
fn unresolvable_push_refspecs_still_refuse_to_plan() {
    let (tmp, target) = push_fixture();
    let repo = crate::GitRepo::discover(tmp.path()).unwrap();
    let sha = repo.resolve_push_source("HEAD").unwrap();
    for argv in [
        vec!["push", "origin", "no-such-branch"],
        vec!["push", "origin", sha.as_str()],
    ] {
        match plan_exact_push(tmp.path(), &args(&argv), Some(&target)) {
            PushPlanning::Unsupported { reason } => assert_eq!(
                reason, "push_refspec_does_not_resolve_to_one_local_ref",
                "{argv:?}"
            ),
            other => panic!("expected refusal for {argv:?}, got {other:?}"),
        }
    }
}

#[test]
fn classifiers_fail_closed_and_detect_destructive_operations() {
    assert_eq!(
        classify_git(&args(&["status"])),
        Some(OperationEffect::Read)
    );
    assert_eq!(classify_git(&args(&["push"])), Some(OperationEffect::Write));
    assert_eq!(
        classify_git(&args(&["push", "--force-with-lease"])),
        Some(OperationEffect::Destructive)
    );
    assert_eq!(classify_git(&args(&["unknown-extension"])), None);
    assert_eq!(
        classify_git(&args(&[
            "-C",
            "/tmp/linked-worktree",
            "merge",
            "--ff-only",
            "abc123"
        ])),
        Some(OperationEffect::Write)
    );
    assert_eq!(classify_git(&args(&["-C"])), None);

    assert_eq!(
        classify_gh(&args(&["pr", "view", "12"])),
        Some(OperationEffect::Read)
    );
    assert_eq!(
        classify_gh(&args(&["pr", "merge", "12"])),
        Some(OperationEffect::Write)
    );
    assert_eq!(
        classify_gh(&args(&["api", "repos/o/r", "--method", "DELETE"])),
        Some(OperationEffect::Destructive)
    );
    assert_eq!(classify_gh(&args(&["extension", "exec", "x"])), None);
}

/// Every classification bypass found in the 2026-09-23 audit, one row
/// each. A row that stops holding reopens a way to hide a destructive or
/// remote write behind a milder label.
#[test]
fn classification_closes_the_audited_bypasses() {
    use OperationEffect::{Destructive, Read, Write};
    let git_rows: &[(&[&str], Option<OperationEffect>)] = &[
        (&["push", "origin", "+main:main"], Some(Destructive)),
        (&["push", "-uf", "origin", "main"], Some(Destructive)),
        (&["push", "-d", "origin", "topic"], Some(Destructive)),
        (&["push", "-u", "origin", "topic"], Some(Write)),
        (&["clean", "-fdx"], Some(Destructive)),
        (&["clean", "-xdf"], Some(Destructive)),
        (&["branch", "-Df", "topic"], Some(Destructive)),
        (&["branch", "-f", "topic", "HEAD~1"], Some(Destructive)),
        (&["branch", "-vv"], Some(Read)),
        (&["tag", "-fa", "v1", "-m", "release"], Some(Destructive)),
        (&["reset", "--hard", "HEAD~1"], Some(Destructive)),
        (&["reset", "HEAD~1"], Some(Write)),
        (&["update-ref", "-d", "refs/heads/main"], Some(Destructive)),
        (&["send-pack", "origin", "+main:main"], Some(Destructive)),
        (&["rev-list", "--count", "HEAD"], Some(Read)),
        (&["config", "--get", "user.name"], Some(Read)),
        (&["config", "user.name", "x"], Some(Write)),
    ];
    for (row, expected) in git_rows {
        assert_eq!(classify_git(&args(row)), *expected, "git {row:?}");
    }
    assert_eq!(
        classify_gh(&args(&["api", "-XDELETE", "repos/o/r/git/refs/heads/x"])),
        Some(Destructive)
    );
    assert_eq!(
        classify_gh(&args(&["api", "-Xget", "repos/o/r"])),
        Some(Read)
    );
}

#[test]
fn provider_read_budgets_keep_github_bounded_and_git_unchanged() {
    assert_eq!(GITHUB_READ_OPERATION_BUDGET, Duration::from_secs(30));
    assert_eq!(GIT_READ_OPERATION_BUDGET, Duration::from_secs(90));
    assert_eq!(
        read_operation_budget_from(None, GITHUB_READ_OPERATION_BUDGET),
        Duration::from_secs(30)
    );
    assert_eq!(
        read_operation_budget_from(None, GIT_READ_OPERATION_BUDGET),
        Duration::from_secs(90)
    );
    assert_eq!(
        read_operation_budget_from(Some("7"), GITHUB_READ_OPERATION_BUDGET),
        Duration::from_secs(7),
        "a configured budget must remain available"
    );
    assert_eq!(
        read_operation_budget_from(Some("0"), GITHUB_READ_OPERATION_BUDGET),
        Duration::from_secs(30),
        "zero is not a usable operation budget"
    );
    assert_eq!(
        read_operation_budget_from(Some("invalid"), GIT_READ_OPERATION_BUDGET),
        Duration::from_secs(90),
        "invalid configuration must fall back to the provider default"
    );
}

#[test]
fn an_unbounded_read_gets_the_read_budget_and_writes_keep_theirs() {
    // #555/#706: an ordinary GitHub read gets a provider deadline by default.
    let issue_list = gh(&["issue", "list"]);
    let issue_list_effect = classify_gh(&issue_list).expect("issue list is classified");
    assert_eq!(issue_list_effect, OperationEffect::Read);
    let issue_list_long_running = is_long_running_read(OperationProvider::Github, &issue_list);
    assert!(
        !issue_list_long_running,
        "an ordinary issue list should get the default read bound"
    );
    let read = AdmissionDeadline::start(QueueWait::Forever).bounded_for(
        issue_list_effect,
        issue_list_long_running,
        OperationProvider::Github,
    );
    let configured = std::env::var("AETHYME_BROKER_READ_BUDGET_SECS").ok();
    assert_eq!(
        read.budget,
        Some(read_operation_budget_from(
            configured.as_deref(),
            GITHUB_READ_OPERATION_BUDGET,
        ))
    );
    assert!(read.at.is_some());

    // Git keeps its longer default; a caller's own bound still wins.
    let git_status = args(&["status"]);
    let git_status_effect = classify_git(&git_status).expect("git status is classified");
    assert_eq!(git_status_effect, OperationEffect::Read);
    let git_read = AdmissionDeadline::start(QueueWait::Forever).bounded_for(
        git_status_effect,
        false,
        OperationProvider::Git,
    );
    assert_eq!(
        git_read.budget,
        Some(read_operation_budget_from(
            configured.as_deref(),
            GIT_READ_OPERATION_BUDGET,
        ))
    );

    // A caller's own bound wins, and writes keep the wait they asked for.
    let explicit = AdmissionDeadline::start(QueueWait::Seconds(5)).bounded_for(
        OperationEffect::Read,
        false,
        OperationProvider::Github,
    );
    assert_eq!(explicit.budget, Some(Duration::from_secs(5)));
    for effect in [OperationEffect::Write, OperationEffect::Destructive] {
        let write = AdmissionDeadline::start(QueueWait::Forever).bounded_for(
            effect,
            false,
            OperationProvider::Github,
        );
        assert_eq!(write.budget, None, "{effect:?} must stay unbounded");
        assert!(write.at.is_none());
    }
}

/// #555 review: a read that is long by design skips the automatic default
/// budget; caller-selected `--queue-timeout` and `--no-wait` bounds still apply.
fn assert_long_running_read_is_exempt(args: &[&str]) {
    let args = gh(args);
    assert_eq!(classify_gh(&args), Some(OperationEffect::Read), "{args:?}");
    assert!(
        is_long_running_read(OperationProvider::Github, &args),
        "{args:?}"
    );
    let long_running = is_long_running_read(OperationProvider::Github, &args);
    let admission = AdmissionDeadline::start(QueueWait::Forever).bounded_for(
        OperationEffect::Read,
        long_running,
        OperationProvider::Github,
    );
    assert_eq!(admission.budget, None, "{args:?} must stay unbounded");

    let no_wait = AdmissionDeadline::start(QueueWait::Refuse).bounded_for(
        OperationEffect::Read,
        long_running,
        OperationProvider::Github,
    );
    assert_eq!(
        no_wait.budget,
        Some(NO_WAIT_ADMISSION_BUDGET),
        "`--no-wait` remains bounded for {args:?}"
    );

    let explicit = AdmissionDeadline::start(QueueWait::Seconds(5)).bounded_for(
        OperationEffect::Read,
        long_running,
        OperationProvider::Github,
    );
    assert_eq!(
        explicit.budget,
        Some(Duration::from_secs(5)),
        "an explicit caller bound still applies to {args:?}"
    );
}

#[test]
fn run_watch_is_exempt_from_the_read_budget() {
    assert_long_running_read_is_exempt(&["run", "watch", "123"]);
}

#[test]
fn pr_checks_watch_is_exempt_from_the_read_budget() {
    assert_long_running_read_is_exempt(&["pr", "checks", "12", "--watch"]);
}

#[test]
fn run_view_log_is_exempt_from_the_read_budget() {
    assert_long_running_read_is_exempt(&["run", "view", "123", "--log"]);
    assert_long_running_read_is_exempt(&["run", "view", "123", "--log-failed"]);
}

#[test]
fn downloads_are_exempt_from_the_read_budget() {
    assert_long_running_read_is_exempt(&["run", "download", "123"]);
    assert_long_running_read_is_exempt(&["release", "download", "v1.0.0"]);
}

#[test]
fn paginated_api_reads_are_exempt_from_the_read_budget() {
    assert_long_running_read_is_exempt(&["api", "repos/o/r/issues", "--paginate"]);
}

#[test]
fn short_reads_and_git_keep_the_read_budget() {
    for args in [
        gh(&["api", "repos/o/r/issues/230/comments?per_page=100&page=1"]),
        gh(&["pr", "view", "12"]),
        gh(&["pr", "checks", "12"]),
        gh(&["run", "view", "123"]),
    ] {
        assert!(
            !is_long_running_read(OperationProvider::Github, &args),
            "{args:?}"
        );
    }
    assert!(!is_long_running_read(
        OperationProvider::Git,
        &gh(&["log", "--watch"])
    ));
}

#[test]
fn humanize_ms_reads_at_every_scale() {
    assert_eq!(humanize_ms(850), "850ms");
    assert_eq!(humanize_ms(4_200), "4.2s");
    assert_eq!(humanize_ms(91_000), "1m 31s");
}

#[test]
fn repeated_program_names_are_normalized_before_classification() {
    let mut git = args(&["git", "push", "origin", "main"]);
    normalize_repeated_program_name(OperationProvider::Git, &mut git);
    assert_eq!(git, args(&["push", "origin", "main"]));
    assert_eq!(
        classify_git(&git),
        classify_git(&args(&["push", "origin", "main"]))
    );

    let mut with_directory = args(&["-C", "/tmp/r", "git", "status"]);
    normalize_repeated_program_name(OperationProvider::Git, &mut with_directory);
    assert_eq!(with_directory, args(&["-C", "/tmp/r", "status"]));

    let mut gh = args(&["gh", "pr", "merge", "1"]);
    normalize_repeated_program_name(OperationProvider::Github, &mut gh);
    assert_eq!(gh, args(&["pr", "merge", "1"]));
    assert_eq!(classify_gh(&gh), classify_gh(&args(&["pr", "merge", "1"])));

    let mut normal = args(&["status"]);
    normalize_repeated_program_name(OperationProvider::Git, &mut normal);
    assert_eq!(normal, args(&["status"]));
    let mut dangerous = args(&["git", "-c", "alias.p=!echo unsafe", "p"]);
    normalize_repeated_program_name(OperationProvider::Git, &mut dangerous);
    assert!(refuse_code_executing_git_options_with_env(&dangerous, |_| false).is_err());

    let mut empty = args(&["git"]);
    normalize_repeated_program_name(OperationProvider::Git, &mut empty);
    assert!(empty.is_empty());
}

#[test]
fn an_unrecognized_command_cannot_be_declared_a_read() {
    assert!(resolve_effect(None, Some(OperationEffect::Read)).is_err());
    assert!(resolve_effect(None, Some(OperationEffect::Write)).is_ok());
    assert!(resolve_effect(Some(OperationEffect::Read), Some(OperationEffect::Read)).is_ok());
}

#[test]
fn code_executing_git_config_is_refused_before_the_subcommand() {
    for row in [
        &["-c", "alias.p=push", "p", "origin", "HEAD:main"][..],
        &["-calias.p=push", "p"][..],
        &["-c", "Core.HooksPath=/tmp/h", "commit", "-m", "x"][..],
        &["--config-env=core.sshCommand=SSH", "fetch"][..],
        &["--exec-path=/tmp/x", "status"][..],
    ] {
        assert!(
            refuse_code_executing_git_options(&args(row)).is_err(),
            "{row:?} must be refused"
        );
    }
    for row in [
        &["-c", "user.name=x", "commit", "-m", "x"][..],
        &["-C", "/tmp/repo", "status"][..],
        // Subcommand options are not global config: `commit -c` reuses a message.
        &["commit", "-c", "HEAD"][..],
    ] {
        assert!(
            refuse_code_executing_git_options(&args(row)).is_ok(),
            "{row:?} must be allowed"
        );
    }
}

#[test]
fn repository_lock_reports_progress_while_waiting() {
    let root = tempfile::tempdir().unwrap();
    let held = RepositoryWriteLock::acquire(
        root.path(),
        "owner/repo",
        1,
        None,
        || Ok("session 1".into()),
        QueueWait::Refuse,
        |_, _| {},
    )
    .unwrap();
    let root_path = root.path().to_path_buf();
    let (sender, receiver) = std::sync::mpsc::channel();
    let waiter = std::thread::spawn(move || {
        RepositoryWriteLock::acquire_with_progress_interval(
            &root_path,
            "owner/repo",
            (2, Some(9)),
            || Ok("session 1".into()),
            QueueWait::Seconds(3),
            Duration::from_millis(50),
            move |holder, elapsed| {
                sender.send((holder.to_owned(), elapsed)).unwrap();
            },
        )
    });
    let progress = receiver.recv_timeout(Duration::from_secs(2));
    // Another terminal's `broker status` sees who waits, on what, behind whom.
    let waiting = crate::waiters::current_waiters(root.path(), crate::clock::epoch_ms());
    drop(held);
    let acquired = waiter.join().unwrap().unwrap();
    let (holder, elapsed) = progress.expect("a waiting writer should report progress");
    assert_eq!(holder, "session 1");
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(waiting[0].session_id, Some(9));
    assert_eq!(waiting[0].kind, crate::waiters::WAIT_COORDINATED_WRITE_LOCK);
    assert_eq!(waiting[0].resource, "owner/repo");
    assert_eq!(waiting[0].holder, "session 1");
    assert!(
        crate::waiters::current_waiters(root.path(), crate::clock::epoch_ms()).is_empty(),
        "an acquired lock is no longer waited for"
    );
    assert!(elapsed >= Duration::from_millis(50), "{elapsed:?}");
    assert!(acquired.queue_wait_ms > 0);
}

#[test]
fn a_failing_holder_lookup_does_not_abort_a_progress_reporting_wait() {
    let root = tempfile::tempdir().unwrap();
    let held = RepositoryWriteLock::acquire(
        root.path(),
        "owner/repo",
        1,
        None,
        || Ok("session 1".into()),
        QueueWait::Refuse,
        |_, _| {},
    )
    .unwrap();
    let root_path = root.path().to_path_buf();
    let (sender, receiver) = std::sync::mpsc::channel();
    let waiter = std::thread::spawn(move || {
        let mut lookups = 0;
        RepositoryWriteLock::acquire_with_progress_interval(
            &root_path,
            "owner/repo",
            (2, Some(9)),
            move || {
                lookups += 1;
                if lookups == 1 {
                    Ok("session 1".into())
                } else {
                    Err(BrokerOpError::RepresentationUnavailable {
                        reason: "database is locked".into(),
                    })
                }
            },
            QueueWait::Seconds(5),
            Duration::from_millis(50),
            move |holder, _| {
                let _ = sender.send(holder.to_owned());
            },
        )
    });
    let progress = receiver
        .recv_timeout(Duration::from_secs(2))
        .expect("the wait must keep reporting after a failed holder lookup");
    drop(held);
    waiter
        .join()
        .unwrap()
        .expect("a failed progress lookup must not abort the wait");
    assert_eq!(progress, "holder unavailable");
}

/// `--no-wait` must still bound its own preparation. Without a budget it
/// inherits the unbounded wait it exists to avoid (#219).
#[test]
fn no_wait_admission_is_bounded_and_forever_is_not() {
    assert!(AdmissionDeadline::start(QueueWait::Refuse).at.is_some());
    assert!(
        AdmissionDeadline::start(QueueWait::Seconds(60))
            .at
            .is_some()
    );
    assert!(AdmissionDeadline::start(QueueWait::Forever).at.is_none());
    assert_eq!(
        AdmissionDeadline::start(QueueWait::Forever).budget_label(),
        "unbounded"
    );
}

/// The budget is shared between preparation and the lock, so a bounded
/// request cannot spend its timeout twice.
#[test]
fn the_lock_only_gets_what_preparation_left() {
    let admission = AdmissionDeadline::start(QueueWait::Seconds(60));
    match admission.remaining_queue_wait(QueueWait::Seconds(60)) {
        QueueWait::Seconds(left) => assert!(left <= 60, "{left}"),
        other => panic!("expected a narrowed bound, got {other:?}"),
    }

    // A caller who asked to refuse still refuses; one who asked to wait
    // forever still waits.
    assert_eq!(
        admission.remaining_queue_wait(QueueWait::Refuse),
        QueueWait::Refuse
    );
    assert_eq!(
        AdmissionDeadline::start(QueueWait::Forever).remaining_queue_wait(QueueWait::Forever),
        QueueWait::Forever
    );
}

/// A provider stopped at its deadline is stopped with every process it
/// started, as a push's `pack-objects`, remote helper and `ssh` are: a
/// descendant left running is gone afterwards, both when the provider still
/// waits for it and when the provider already exited while the descendant
/// holds its output pipes. The deadline is kept either way. Killing only the
/// provider, as before, left the descendant running past the deadline.
#[cfg(unix)]
#[test]
fn a_timed_out_provider_is_stopped_with_every_process_it_started() {
    for leader_tail in ["wait", "exit 0"] {
        let tmp = tempfile::tempdir().unwrap();
        let release = tmp.path().join("release-descendant");
        let pid_file = tmp.path().join("descendant.pid");
        let mut command = Command::new("sh");
        command.args([
            "-c",
            &format!(
                "(i=0; while [ ! -e \"$1\" ] && [ \"$i\" -lt 600 ]; do sleep 0.05; i=$((i + 1)); done) & echo $! > \"$2.tmp\" && mv \"$2.tmp\" \"$2\"; printf child; {leader_tail}"
            ),
            "sh",
            release.to_str().unwrap(),
            pid_file.to_str().unwrap(),
        ]);
        let started = std::time::Instant::now();
        let budget = Duration::from_secs(2);
        let error = crate::bounded_output::without_terminal_check(|| {
            output_within(
                command,
                AdmissionDeadline {
                    started,
                    at: Some(started + budget),
                    budget: Some(budget),
                },
                "owner/repo",
                "capturing provider output",
                None,
            )
        });
        let provider_wait = started.elapsed();
        let descendant: i32 = std::fs::read_to_string(&pid_file)
            .expect("the provider recorded its descendant")
            .trim()
            .parse()
            .unwrap();
        let gone = crate::bounded_output::process_gone_within(descendant, Duration::from_secs(5));
        std::fs::write(&release, b"release").unwrap();

        assert!(
            gone,
            "{leader_tail}: the descendant outlived the provider's deadline"
        );
        assert!(
            provider_wait < Duration::from_secs(4),
            "{leader_tail}: stopping the group exceeded the 2s deadline by too much: {provider_wait:?}"
        );
        assert!(
            matches!(&error, Err(BrokerOpError::AdmissionTimedOut { .. })),
            "{leader_tail}: a provider stopped at its deadline must time out, got {error:?}"
        );
    }
}

#[test]
fn capture_limit_boundary_flags_only_omitted_bytes() {
    let mut capture = OutputCaptureState::new(4);
    capture.append(b"1234");
    assert_eq!(capture.bytes, b"1234");
    assert!(!capture.truncated, "exactly-at-limit output is complete");

    capture.append(b"5");
    assert_eq!(capture.bytes, b"1234");
    assert!(capture.truncated, "the first omitted byte marks truncation");
}

#[test]
fn truncated_failure_stderr_is_not_persisted_as_a_tail() {
    let mut details = json!({"output_truncated": {"stdout": false, "stderr": true}});
    add_failure_stderr_if_complete(&mut details, b"captured prefix", true);

    assert_eq!(details["output_truncated"]["stderr"], true);
    assert!(details.get("failure_output").is_none());

    let mut complete_details = json!({});
    add_failure_stderr_if_complete(&mut complete_details, b"complete diagnostic", false);
    assert_eq!(
        complete_details["failure_output"]["stderr_tail"],
        json!(["complete diagnostic"])
    );
}

#[cfg(unix)]
#[test]
fn capture_limit_keeps_draining_and_preserves_provider_exit_status() {
    let mut command = Command::new("sh");
    command.args([
        "-c",
        "head -c 1048576 /dev/zero; head -c 1048576 /dev/zero >&2",
    ]);
    let output = output_within_capture_limit(
        command,
        AdmissionDeadline::start(QueueWait::Seconds(10)),
        "owner/repo",
        "testing bounded output capture",
        None,
        8,
    )
    .expect("the readers keep draining after the capture limit");

    assert!(output.status.success());
    assert_eq!(output.stdout, [0; 8]);
    assert_eq!(output.stderr, [0; 8]);
    assert!(output.stdout_truncated);
    assert!(output.stderr_truncated);
}

#[test]
fn discarded_output_reader_drains_without_retaining_after_timeout() {
    struct GatedReader {
        started: Option<std::sync::mpsc::Sender<()>>,
        release: std::sync::mpsc::Receiver<()>,
        sent: bool,
    }

    impl std::io::Read for GatedReader {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            if self.sent {
                return Ok(0);
            }
            self.sent = true;
            let _notified = self.started.take().expect("one read start").send(());
            self.release
                .recv()
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            let payload = b"arrived after timeout";
            buffer[..payload.len()].copy_from_slice(payload);
            Ok(payload.len())
        }
    }

    let capture = Arc::new(Mutex::new(OutputCaptureState::new(64)));
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let (done_tx, _done_rx) = std::sync::mpsc::channel();
    let reader = spawn_output_reader(
        GatedReader {
            started: Some(started_tx),
            release: release_rx,
            sent: false,
        },
        Arc::clone(&capture),
        None,
        "provider stdout",
        done_tx,
    );

    started_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("the detached reader reached its blocking read");
    discard_output_capture(&capture);
    release_tx.send(()).unwrap();
    join_output_reader(reader).unwrap();

    let (bytes, truncated) = finish_output_capture(&capture);
    assert!(bytes.is_empty());
    assert!(!truncated);
    let capture = capture.lock().unwrap();
    assert_eq!(
        capture.bytes.capacity(),
        0,
        "timeout releases the buffer allocation"
    );
}

/// The defect itself: preparation that outruns the budget must be killed
/// and reported, not waited on. A wedged remote is what this stands in for.
#[test]
fn preparation_that_outruns_the_budget_is_killed_and_reported() {
    let mut sleeper = Command::new("sleep");
    sleeper.arg("30");
    let started = std::time::Instant::now();
    let error = output_within(
        sleeper,
        AdmissionDeadline::start(QueueWait::Seconds(1)),
        "owner/repo",
        "running the pre-push dry run",
        None,
    )
    .expect_err("a child outliving the budget must not be waited on");

    match error {
        BrokerOpError::AdmissionTimedOut {
            repository,
            stage,
            budget,
        } => {
            assert_eq!(repository, "owner/repo");
            assert_eq!(stage, "running the pre-push dry run");
            assert_eq!(budget, humanize_duration(1));
        }
        other => panic!("expected AdmissionTimedOut, got {other:?}"),
    }
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "returned after {:?}, so the child was waited on rather than killed",
        started.elapsed()
    );
}

#[test]
fn failed_pre_push_hook_marks_remote_write_as_not_contacted() {
    let tmp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(
            tmp.path(),
            r#"{"event":"child_start","child_id":1,"child_class":"hook","hook_name":"pre-push","argv":[".git/hooks/pre-push","origin"]}
{"event":"child_exit","child_id":1,"code":1}
"#,
        )
        .unwrap();
    let trace = inspect_git_transfer_trace(tmp.path());
    assert_eq!(
        trace.remote_contact(),
        Some(RemoteContactEvidence {
            remote_contact: "not_contacted",
            remote_write_contact: "not_contacted",
            remote_not_contacted: true,
        })
    );

    std::fs::write(
        tmp.path(),
        r#"{"event":"child_start","child_id":1,"argv":[".git/hooks/pre-push","origin"]}
{"event":"child_exit","child_id":1,"code":1}
{"event":"child_start","child_id":2,"argv":["git-receive-pack","repo.git"]}
"#,
    )
    .unwrap();
    let trace = inspect_git_transfer_trace(tmp.path());
    assert_eq!(
        trace.remote_contact(),
        Some(RemoteContactEvidence {
            remote_contact: "contacted",
            remote_write_contact: "not_contacted",
            remote_not_contacted: false,
        })
    );
}

/// A real `git push` (Git 2.55.0) to a local bare repository whose
/// `pre-push` hook runs `git rev-parse HEAD` and sleeps one second, captured
/// with `GIT_TRACE2_EVENT`. Paths are scrubbed; `cmd_ancestry`, `def_repo`,
/// `version`, `data` and most nested events are dropped, and `thread`, `file`,
/// `line` and `pid` removed. Kept nested: the hook's own Git command and
/// `receive-pack`'s child 1, whose id collides with the hook's.
const PUSH_TRACE_WITH_PRE_PUSH_HOOK: &str = r#"{"event":"start","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda","time":"2026-11-12T21:33:06.463477Z","t_abs":0.003338,"argv":["git","push","-q","origin","HEAD:refs/heads/main"]}
{"event":"region_enter","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda","time":"2026-11-12T21:33:06.464039Z","repo":1,"nesting":1,"category":"push","label":"transport_push"}
{"event":"region_enter","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda","time":"2026-11-12T21:33:06.464670Z","repo":1,"nesting":2,"category":"transport_push","label":"get_refs_list"}
{"event":"child_start","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda","time":"2026-11-12T21:33:06.464695Z","child_id":0,"child_class":"transport/file","use_shell":true,"argv":["git-receive-pack '/tmp/push-trace/remote.git'"]}
{"event":"region_leave","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda","time":"2026-11-12T21:33:06.476984Z","repo":1,"t_rel":0.01231,"nesting":2,"category":"transport_push","label":"get_refs_list"}
{"event":"region_enter","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda","time":"2026-11-12T21:33:06.477064Z","nesting":2,"category":"hook","label":"pre-push","msg":"max:1"}
{"event":"child_start","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda","time":"2026-11-12T21:33:06.477074Z","child_id":1,"child_class":"hook","hook_name":"pre-push","use_shell":false,"argv":[".git/hooks/pre-push","origin","/tmp/push-trace/remote.git"]}
{"event":"start","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda/20261112T213306.630695Z-H2a4a7172-P00008fdf","time":"2026-11-12T21:33:06.630832Z","t_abs":0.002859,"argv":["git","rev-parse","HEAD"]}
{"event":"exit","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda/20261112T213306.630695Z-H2a4a7172-P00008fdf","time":"2026-11-12T21:33:06.631266Z","t_abs":0.003294,"code":0}
{"event":"child_exit","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda","time":"2026-11-12T21:33:07.634784Z","child_id":1,"code":0,"t_rel":1.15769}
{"event":"region_leave","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda","time":"2026-11-12T21:33:07.634847Z","t_rel":1.157782,"nesting":2,"category":"hook","label":"pre-push"}
{"event":"region_enter","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda","time":"2026-11-12T21:33:07.634864Z","repo":1,"nesting":2,"category":"transport_push","label":"push_refs"}
{"event":"child_start","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda","time":"2026-11-12T21:33:07.634981Z","child_id":2,"child_class":"?","use_shell":false,"argv":["git","pack-objects","--all-progress-implied","--revs","--stdout","--thin","--delta-base-offset","-q"]}
{"event":"child_exit","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda","time":"2026-11-12T21:33:07.650525Z","child_id":2,"code":0,"t_rel":0.015534}
{"event":"child_start","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda/20261112T213306.475468Z-H2a4a7172-P00008fdb","time":"2026-11-12T21:33:07.665177Z","child_id":1,"child_class":"?","use_shell":false,"argv":["git","rev-list","--objects","--stdin","--not","--exclude-hidden=receive","--all","--quiet","--alternate-refs"]}
{"event":"child_exit","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda/20261112T213306.475468Z-H2a4a7172-P00008fdb","time":"2026-11-12T21:33:07.691695Z","child_id":1,"code":0,"t_rel":0.026508}
{"event":"child_exit","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda","time":"2026-11-12T21:33:07.707027Z","child_id":0,"code":0,"t_rel":1.242328}
{"event":"region_leave","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda","time":"2026-11-12T21:33:07.707066Z","repo":1,"t_rel":0.072202,"nesting":2,"category":"transport_push","label":"push_refs"}
{"event":"region_leave","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda","time":"2026-11-12T21:33:07.708699Z","repo":1,"t_rel":1.244659,"nesting":1,"category":"push","label":"transport_push"}
{"event":"exit","sid":"20261112T213306.463315Z-H2a4a7172-P00008fda","time":"2026-11-12T21:33:07.708734Z","t_abs":1.248595,"code":0}
"#;

/// The same push with no hook installed, top-level events only.
const PUSH_TRACE_WITHOUT_HOOK: &str = r#"{"event":"start","sid":"20261112T213429.734257Z-H2a4a7172-P0000b227","time":"2026-11-12T21:34:29.734435Z","t_abs":0.004581,"argv":["git","push","-q","origin","HEAD:refs/heads/main"]}
{"event":"region_enter","sid":"20261112T213429.734257Z-H2a4a7172-P0000b227","time":"2026-11-12T21:34:29.734990Z","repo":1,"nesting":1,"category":"push","label":"transport_push"}
{"event":"region_enter","sid":"20261112T213429.734257Z-H2a4a7172-P0000b227","time":"2026-11-12T21:34:29.735800Z","repo":1,"nesting":2,"category":"transport_push","label":"get_refs_list"}
{"event":"child_start","sid":"20261112T213429.734257Z-H2a4a7172-P0000b227","time":"2026-11-12T21:34:29.735843Z","child_id":0,"child_class":"transport/file","use_shell":true,"argv":["git-receive-pack '/tmp/push-trace/remote.git'"]}
{"event":"region_leave","sid":"20261112T213429.734257Z-H2a4a7172-P0000b227","time":"2026-11-12T21:34:29.755726Z","repo":1,"t_rel":0.019919,"nesting":2,"category":"transport_push","label":"get_refs_list"}
{"event":"region_enter","sid":"20261112T213429.734257Z-H2a4a7172-P0000b227","time":"2026-11-12T21:34:29.756307Z","repo":1,"nesting":2,"category":"transport_push","label":"push_refs"}
{"event":"child_start","sid":"20261112T213429.734257Z-H2a4a7172-P0000b227","time":"2026-11-12T21:34:29.756406Z","child_id":1,"child_class":"?","use_shell":false,"argv":["git","pack-objects","--all-progress-implied","--revs","--stdout","--thin","--delta-base-offset","-q"]}
{"event":"child_exit","sid":"20261112T213429.734257Z-H2a4a7172-P0000b227","time":"2026-11-12T21:34:29.771906Z","child_id":1,"code":0,"t_rel":0.015495}
{"event":"child_exit","sid":"20261112T213429.734257Z-H2a4a7172-P0000b227","time":"2026-11-12T21:34:29.822451Z","child_id":0,"code":0,"t_rel":0.086597}
{"event":"region_leave","sid":"20261112T213429.734257Z-H2a4a7172-P0000b227","time":"2026-11-12T21:34:29.822473Z","repo":1,"t_rel":0.066168,"nesting":2,"category":"transport_push","label":"push_refs"}
{"event":"region_leave","sid":"20261112T213429.734257Z-H2a4a7172-P0000b227","time":"2026-11-12T21:34:29.823483Z","repo":1,"t_rel":0.088493,"nesting":1,"category":"push","label":"transport_push"}
{"event":"exit","sid":"20261112T213429.734257Z-H2a4a7172-P0000b227","time":"2026-11-12T21:34:29.823504Z","t_abs":0.09365,"code":0}
"#;

#[test]
fn push_process_time_splits_at_the_pre_push_hook_of_a_real_trace() {
    // Trace2 puts no `t_abs` on `child_start`; the hook's start is its
    // wall-clock `time` measured from the top-level `start` event:
    // 06.477074 - 06.463477 + t_abs 0.003338 = 16.935 ms.
    let trace = parse_git_transfer_trace(PUSH_TRACE_WITH_PRE_PUSH_HOOK);
    assert!(trace.pre_push_hook);
    assert!(!trace.pre_push_hook_failed);
    assert!(trace.remote_transport);
    assert_eq!(trace.pre_push_hook_started_ms, Some(17));
    assert_eq!(trace.pre_push_hook_ms, Some(1158));
    assert_eq!(trace.remote_refs_read_ms, Some(17));
    // The process ran 1.248595 s by its own `exit` event.
    let split = push_process_split(&trace, std::time::Duration::from_millis(1_249)).unwrap();
    assert_eq!(
        split.map(|(name, elapsed)| (name, elapsed.as_millis())),
        [
            ("push_git_process_before_hook", 17),
            ("push_git_process_hook", 1158),
            ("push_git_process_after_hook", 74),
        ]
    );

    // A nested process's child 1 is not the hook, even when it fails.
    let nested_failure = PUSH_TRACE_WITH_PRE_PUSH_HOOK.replace(
        r#""time":"2026-11-12T21:33:07.691695Z","child_id":1,"code":0"#,
        r#""time":"2026-11-12T21:33:07.691695Z","child_id":1,"code":1"#,
    );
    assert_ne!(nested_failure, PUSH_TRACE_WITH_PRE_PUSH_HOOK);
    assert!(!parse_git_transfer_trace(&nested_failure).pre_push_hook_failed);
}

#[test]
fn push_without_a_hook_splits_at_the_ref_read_with_a_zero_hook() {
    let trace = parse_git_transfer_trace(PUSH_TRACE_WITHOUT_HOOK);
    assert!(!trace.pre_push_hook);
    assert_eq!(trace.pre_push_hook_started_ms, None);
    // get_refs_list left at 29.755726 - 29.734435 + t_abs 0.004581 = 25.872 ms.
    assert_eq!(trace.remote_refs_read_ms, Some(26));
    let split = push_process_split(&trace, std::time::Duration::from_millis(94)).unwrap();
    assert_eq!(
        split.map(|(name, elapsed)| (name, elapsed.as_millis())),
        [
            ("push_git_process_before_hook", 26),
            ("push_git_process_hook", 0),
            ("push_git_process_after_hook", 68),
        ]
    );
    // An empty or unreadable trace has no split point at all.
    assert!(
        push_process_split(
            &GitTransferTrace::default(),
            std::time::Duration::from_secs(1)
        )
        .is_none()
    );
    // A hook whose exit is missing is not split as if it had not run.
    let unfinished = PUSH_TRACE_WITH_PRE_PUSH_HOOK
        .lines()
        .filter(|line| !line.contains(r#""child_id":1,"code":0,"t_rel":1.15769"#))
        .collect::<Vec<_>>()
        .join("\n");
    let trace = parse_git_transfer_trace(&unfinished);
    assert!(trace.pre_push_hook && trace.pre_push_hook_ms.is_none());
    assert!(push_process_split(&trace, std::time::Duration::from_secs(1)).is_none());
}

#[test]
fn push_timeout_attributes_an_interrupted_hook_and_preserves_unknowns() {
    let elapsed = Duration::from_millis(1_000);
    let prefix = PUSH_TRACE_WITH_PRE_PUSH_HOOK
        .lines()
        .take_while(|line| !line.contains("git\",\"rev-parse"))
        .collect::<Vec<_>>()
        .join("\n");
    let trace = parse_git_transfer_trace(&prefix);
    let timing = push_timeout_timing(&trace, elapsed);
    assert_eq!(timing["stage"], "pre_push_hook");
    assert_eq!(timing["before_hook_ms"], 17);
    assert_eq!(timing["hook_elapsed_ms"], 983);
    assert!(timing.get("after_hook_ms").is_none());

    let trace = parse_git_transfer_trace(PUSH_TRACE_WITHOUT_HOOK);
    let timing = push_timeout_timing(&trace, elapsed);
    assert_eq!(timing["stage"], "transfer");
    assert_eq!(timing["hook_ms"], 0);
    assert_eq!(timing["after_hook_ms"], 974);

    let timing = push_timeout_timing(&GitTransferTrace::default(), elapsed);
    assert_eq!(timing["stage"], "unknown");
    assert!(timing.get("hook_ms").is_none());
}

/// A push stopped while its own pre-push hook ran never sent a ref update,
/// so its timeout is a plain failure. A finished hook, a started transfer or
/// a trace with no hook proves nothing of the kind.
#[test]
fn only_a_push_stopped_inside_its_hook_is_proven_unsent() {
    let prefix = PUSH_TRACE_WITH_PRE_PUSH_HOOK
        .lines()
        .take_while(|line| !line.contains("git\",\"rev-parse"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(parse_git_transfer_trace(&prefix).killed_in_pre_push_hook());
    assert!(!parse_git_transfer_trace(PUSH_TRACE_WITH_PRE_PUSH_HOOK).killed_in_pre_push_hook());
    assert!(!parse_git_transfer_trace(PUSH_TRACE_WITHOUT_HOOK).killed_in_pre_push_hook());
    assert!(!GitTransferTrace::default().killed_in_pre_push_hook());

    // A trace that stops before the ref listing ends (Git stops writing
    // Trace2 on a write error) proves nothing, even with a hook in it.
    let truncated = PUSH_TRACE_WITH_PRE_PUSH_HOOK
        .lines()
        .filter(|line| {
            !line.contains(r#""label":"get_refs_list""#) || line.contains("region_enter")
        })
        .take_while(|line| !line.contains("git\",\"rev-parse"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!parse_git_transfer_trace(&truncated).killed_in_pre_push_hook());

    // A child whose command line merely mentions `pre-push` (here a remote
    // URL) is not the hook.
    let url_only = prefix
        .replace(
            r#""child_class":"hook","hook_name":"pre-push","#,
            r#""child_class":"transport","#,
        )
        .replace(
            ".git/hooks/pre-push",
            "git-remote-https\",\"https://h/pre-push.git",
        );
    assert!(!parse_git_transfer_trace(&url_only).killed_in_pre_push_hook());
}

/// A real `git push https://host.invalid/o/r.git HEAD:refs/heads/x` (Git
/// 2.55.0) that failed with "Could not resolve host", captured with
/// `GIT_TRACE2_EVENT`. Version, parameter and nested start/exit events are
/// dropped, and `thread`, `file`, `line`, `pid` and `repo` removed.
const PUSH_TRACE_DNS_FAILURE: &str = r#"{"event":"start","sid":"20261113T104329.854526Z-He200009f-P0001269a","time":"2026-11-13T10:43:29.855026Z","t_abs":0.006079,"argv":["git","push","https://host.invalid/o/r.git","HEAD:refs/heads/x"]}
{"event":"child_start","sid":"20261113T104329.854526Z-He200009f-P0001269a","time":"2026-11-13T10:43:29.856663Z","child_id":0,"child_class":"remote-https","use_shell":false,"argv":["git","remote-https","https://host.invalid/o/r.git","https://host.invalid/o/r.git"]}
{"event":"child_start","sid":"20261113T104329.854526Z-He200009f-P0001269a/20261113T104329.870901Z-He200009f-P0001269c","time":"2026-11-13T10:43:29.871764Z","child_id":0,"child_class":"dashed","use_shell":false,"argv":["git-remote-https","https://host.invalid/o/r.git","https://host.invalid/o/r.git"]}
{"event":"region_enter","sid":"20261113T104329.854526Z-He200009f-P0001269a","time":"2026-11-13T10:43:29.904270Z","nesting":1,"category":"push","label":"transport_push"}
{"event":"region_enter","sid":"20261113T104329.854526Z-He200009f-P0001269a","time":"2026-11-13T10:43:29.905942Z","nesting":2,"category":"transport_push","label":"get_refs_list"}
{"event":"error","sid":"20261113T104329.854526Z-He200009f-P0001269a/20261113T104329.870901Z-He200009f-P0001269c/20261113T104329.898233Z-He200009f-P000126a1","time":"2026-11-13T10:43:39.914747Z","msg":"unable to access 'https://host.invalid/o/r.git/': Could not resolve host: host.invalid"}
{"event":"child_exit","sid":"20261113T104329.854526Z-He200009f-P0001269a/20261113T104329.870901Z-He200009f-P0001269c","time":"2026-11-13T10:43:39.915486Z","child_id":0,"code":128,"t_rel":10.043688}
{"event":"exit","sid":"20261113T104329.854526Z-He200009f-P0001269a","time":"2026-11-13T10:43:39.916046Z","t_abs":10.067097,"code":128}
{"event":"atexit","sid":"20261113T104329.854526Z-He200009f-P0001269a","time":"2026-11-13T10:43:39.916056Z","t_abs":10.067109,"code":128}
"#;

/// The same over SSH (`ssh://git@host.invalid/o/r.git`), top-level events.
const PUSH_TRACE_SSH_RESOLVE_FAILURE: &str = r#"{"event":"start","sid":"20261113T104339.966031Z-He200009f-P00012d45","time":"2026-11-13T10:43:39.966293Z","t_abs":0.00432,"argv":["git","push","ssh://git@host.invalid/o/r.git","HEAD:refs/heads/x"]}
{"event":"region_enter","sid":"20261113T104339.966031Z-He200009f-P00012d45","time":"2026-11-13T10:43:39.967151Z","nesting":1,"category":"push","label":"transport_push"}
{"event":"region_enter","sid":"20261113T104339.966031Z-He200009f-P00012d45","time":"2026-11-13T10:43:39.968081Z","nesting":2,"category":"transport_push","label":"get_refs_list"}
{"event":"child_start","sid":"20261113T104339.966031Z-He200009f-P00012d45","time":"2026-11-13T10:43:39.968122Z","child_id":0,"child_class":"transport/ssh","use_shell":false,"argv":["ssh","git@host.invalid","git-receive-pack '/o/r.git'"]}
{"event":"error","sid":"20261113T104339.966031Z-He200009f-P00012d45","time":"2026-11-13T10:43:39.988603Z","msg":"Could not read from remote repository.\n\nPlease make sure you have the correct access rights\nand the repository exists."}
{"event":"exit","sid":"20261113T104339.966031Z-He200009f-P00012d45","time":"2026-11-13T10:43:39.988641Z","t_abs":0.026668,"code":128}
{"event":"atexit","sid":"20261113T104339.966031Z-He200009f-P00012d45","time":"2026-11-13T10:43:39.988654Z","t_abs":0.02668,"code":128}
"#;

#[test]
fn a_push_that_died_listing_remote_refs_provably_sent_no_update() {
    for trace in [PUSH_TRACE_DNS_FAILURE, PUSH_TRACE_SSH_RESOLVE_FAILURE] {
        let parsed = parse_git_transfer_trace(trace);
        assert!(parsed.remote_refs_list_started);
        assert!(!parsed.remote_refs_list_finished);
        assert_eq!(parsed.exit_code, Some(128));
        assert!(parsed.ended_before_remote_refs_listed(), "{trace}");
    }
}

#[test]
fn a_push_that_got_past_the_ref_listing_stays_unproven() {
    // The listing finished and ref updates were being sent when the
    // process failed: a reset or timeout here may follow a landed update.
    let after_updates = PUSH_TRACE_WITHOUT_HOOK.replace(r#""code":0}"#, r#""code":1}"#);
    assert_ne!(after_updates, PUSH_TRACE_WITHOUT_HOOK);
    let parsed = parse_git_transfer_trace(&after_updates);
    assert_eq!(parsed.exit_code, Some(1));
    assert!(parsed.push_refs_started);
    assert!(!parsed.ended_before_remote_refs_listed());

    // The listing finished but the process died before `push_refs`: still a
    // remote that answered, so it is left to the remote read.
    let listed_then_died = PUSH_TRACE_WITHOUT_HOOK
        .lines()
        .filter(|line| !line.contains("push_refs") && !line.contains(r#""child_id":1"#))
        .collect::<Vec<_>>()
        .join("\n")
        .replace(r#""code":0}"#, r#""code":128}"#);
    let parsed = parse_git_transfer_trace(&listed_then_died);
    assert!(parsed.remote_refs_list_finished && !parsed.push_refs_started);
    assert!(!parsed.ended_before_remote_refs_listed());

    // A hook only runs after the listing, so its presence contradicts it.
    let failed_hook = PUSH_TRACE_WITH_PRE_PUSH_HOOK.replace(r#""code":0}"#, r#""code":1}"#);
    assert!(!parse_git_transfer_trace(&failed_hook).ended_before_remote_refs_listed());
}

#[test]
fn an_incomplete_or_foreign_trace_proves_nothing_about_the_push() {
    // Killed (signal, timeout): no exit event, so how it ended is unknown.
    let killed = PUSH_TRACE_DNS_FAILURE
        .lines()
        .filter(|line| !line.contains(r#""event":"exit""#) && !line.contains(r#""event":"atexit""#))
        .collect::<Vec<_>>()
        .join("\n");
    let parsed = parse_git_transfer_trace(&killed);
    assert!(parsed.remote_refs_list_started && parsed.exit_code.is_none());
    assert!(!parsed.ended_before_remote_refs_listed());

    // A clean exit is not a failure to explain.
    let clean = PUSH_TRACE_DNS_FAILURE.replace(r#""code":128}"#, r#""code":0}"#);
    assert!(!parse_git_transfer_trace(&clean).ended_before_remote_refs_listed());

    // Only the top-level push's regions count: a nested process's listing
    // (a hook's own `git push`, a submodule push) says nothing about it.
    let nested = PUSH_TRACE_DNS_FAILURE.replace(
        r#""sid":"20261113T104329.854526Z-He200009f-P0001269a","#,
        r#""sid":"20261113T104329.854526Z-He200009f-P0001269a/nested","#,
    );
    assert!(!parse_git_transfer_trace(&nested).ended_before_remote_refs_listed());

    // No trace at all.
    assert!(!GitTransferTrace::default().ended_before_remote_refs_listed());
    assert!(!parse_git_transfer_trace("").ended_before_remote_refs_listed());
}

#[test]
fn only_transports_built_into_git_count_as_built_in() {
    for url in [
        "https://github.com/o/r.git",
        "HTTP://github.com/o/r.git",
        "ssh://git@github.com/o/r.git",
        "git+ssh://git@github.com/o/r.git",
        "git://example.com/o/r.git",
        "file:///srv/repos/r.git",
        "git@github.com:o/r.git",
        "/srv/repos/r.git",
        "../r.git",
    ] {
        assert!(is_builtin_transport_url(url), "{url}");
    }
    for url in [
        "ext::sh -c touch% /tmp/x",
        "gcrypt::rsync://example.com/r",
        "custom::anything",
        "svn://example.com/r",
        "ftp://example.com/r.git",
        "persistent-https://example.com/r.git",
        "",
    ] {
        assert!(!is_builtin_transport_url(url), "{url:?}");
    }
}

#[test]
fn a_push_through_a_remote_helper_stays_unproven_whatever_its_trace_shows() {
    let tmp = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(tmp.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
    };
    git(&["init", "-q"]);
    git(&["remote", "add", "origin", "https://example.com/o/r.git"]);
    let trace = parse_git_transfer_trace(PUSH_TRACE_DNS_FAILURE);
    let push = gh_args(&["push", "origin", "HEAD:refs/heads/x"]);
    let decide = |remote: Option<&str>| {
        push_provably_sent_no_update(&push, Some(&trace), tmp.path(), remote)
    };
    assert!(decide(Some("origin")), "a built-in transport qualifies");
    assert!(!decide(None), "no resolved remote proves nothing");
    assert!(!push_provably_sent_no_update(
        &push,
        None,
        tmp.path(),
        Some("origin")
    ));

    // A helper-style push URL runs the helper's code during the listing.
    git(&[
        "remote",
        "set-url",
        "--push",
        "origin",
        "custom::example.com/o/r",
    ]);
    assert!(!decide(Some("origin")), "helper push URL");
    git(&["remote", "set-url", "--push", "origin", "ext::sh -c true"]);
    assert!(!decide(Some("origin")), "ext:: push URL");
    // One helper among several push URLs is enough.
    git(&[
        "remote",
        "set-url",
        "--push",
        "origin",
        "https://example.com/o/r.git",
    ]);
    git(&[
        "remote",
        "set-url",
        "--add",
        "--push",
        "origin",
        "custom::example.com/o/r",
    ]);
    assert!(!decide(Some("origin")), "one helper among push URLs");
    git(&["config", "--unset-all", "remote.origin.pushurl"]);
    assert!(decide(Some("origin")));
    // `remote.<name>.vcs` routes every URL through a helper.
    git(&["config", "remote.origin.vcs", "custom"]);
    assert!(!decide(Some("origin")), "remote.<name>.vcs");
    // A remote that cannot be read proves nothing.
    assert!(!decide(Some("missing")));
}

#[test]
fn a_failed_write_is_counted_as_a_remote_read_only_when_one_decided_it() {
    let read = serde_json::json!({
        "push_reconciliation": { "evidence": { "classification": "failed", "destinations": [] } }
    });
    assert_eq!(
        failed_remote_write_outcome(OperationStatus::Failed, &read),
        "remote_write_failed_by_remote_read"
    );
    assert_eq!(
        failed_remote_write_outcome(OperationStatus::Succeeded, &read),
        "remote_write_succeeded_by_remote_read"
    );
    let observed = serde_json::json!({
        "create_reconciliation": { "evidence": { "source": "post_create_observation" } }
    });
    assert_eq!(
        failed_remote_write_outcome(OperationStatus::Failed, &observed),
        "remote_write_failed_by_remote_read"
    );
    // A URL gh printed is not a remote read, and neither is nothing at all.
    let printed = serde_json::json!({
        "create_reconciliation": { "evidence": { "source": "command_output" } }
    });
    assert_eq!(
        failed_remote_write_outcome(OperationStatus::Succeeded, &printed),
        "remote_write_succeeded_other"
    );
    let unexplained = serde_json::json!({
        "push_reconciliation": { "evidence": { "reason": "exact_push_plan_unavailable" } }
    });
    assert_eq!(
        failed_remote_write_outcome(OperationStatus::Failed, &unexplained),
        "remote_write_failed_other"
    );
}

#[test]
fn a_push_failed_before_remote_refs_keeps_its_plan_and_says_why() {
    let planning = PushPlanning::Unsupported {
        reason: "push_uses_implicit_or_set_expanding_options",
    };
    let value = push_failed_before_remote_refs(&planning);
    assert_eq!(value["failure_class"], PUSH_FAILED_BEFORE_REMOTE_REFS);
    assert_eq!(value["remote_write_contact"], "not_contacted");
    assert_eq!(value["push_reconciliation"]["planning"], "unsupported");
    assert_eq!(
        value["push_reconciliation"]["evidence"]["classification"],
        "failed"
    );
    assert_eq!(
        failed_remote_write_outcome(OperationStatus::Failed, &value),
        "remote_write_failed_before_remote_refs"
    );
}

#[test]
fn a_gh_command_line_its_parser_rejected_sent_nothing() {
    for stderr in [
        "unknown flag: --bogus\n\nUsage:  gh pr create [flags]\n",
        "unknown shorthand flag: 'z' in -z\n",
        "accepts 1 arg(s), received 0\n",
        "required flag(s) \"title\" not set\n",
        "invalid argument \"x\" for \"-L, --limit\" flag: strconv.ParseInt: parsing \"x\": invalid syntax\n",
        "flag needs an argument: --body-file\n",
    ] {
        let unsent = classify_github_unsent_request(
            &gh_args(&["pr", "create", "--bogus"]),
            true,
            Some(1),
            stderr.as_bytes(),
        )
        .unwrap_or_else(|| panic!("{stderr:?} is a parse-time rejection"));
        assert_eq!(unsent["failure_class"], GITHUB_REQUEST_NOT_SENT);
        assert_eq!(unsent["evidence"]["signature"], "argument_parse");
    }
    // The journal keeps the parser's verdict, never the echoed argument.
    let unsent = classify_github_unsent_request(
        &gh_args(&["pr", "create", "-zghp_not_a_real_token"]),
        true,
        Some(1),
        b"unknown shorthand flag: 'z' in -zghp_not_a_real_token\n",
    )
    .unwrap();
    assert_eq!(
        unsent["evidence"]["parser_error"],
        "unknown shorthand flag:"
    );
    assert!(!unsent.to_string().contains("ghp_not_a_real_token"));
    // Not a built-in command: an extension or alias can print anything.
    assert!(
        classify_github_unsent_request(
            &gh_args(&["my-extension", "--bogus"]),
            false,
            Some(1),
            b"unknown flag: --bogus\n",
        )
        .is_none()
    );
    // The message must open stderr; quoted later it is no parser verdict.
    assert!(
        classify_github_unsent_request(
            &gh_args(&["pr", "comment", "1", "--body", "x"]),
            true,
            Some(1),
            b"GraphQL: something failed\nunknown flag: --x\n",
        )
        .is_none()
    );
    // Cancelled (2) or needing authentication (4) is not this exit.
    assert!(
        classify_github_unsent_request(
            &gh_args(&["pr", "create"]),
            true,
            Some(2),
            b"unknown flag: --bogus\n",
        )
        .is_none()
    );
}

#[test]
fn a_single_gh_api_request_that_never_connected_sent_nothing() {
    let api = gh_args(&["api", "-X", "POST", "repos/o/r/issues", "-f", "title=x"]);
    for (stderr, signature) in [
        (
            "error connecting to api.github.com\ncheck your internet connection or https://githubstatus.com\n",
            "dns_resolution",
        ),
        (
            "Post \"https://api.github.com/repos/o/r/issues\": dial tcp 140.82.112.6:443: connect: connection refused\n",
            "connection_not_established",
        ),
        (
            "Post \"https://api.github.com/repos/o/r/issues\": dial tcp 140.82.112.6:443: connect: network is unreachable\n",
            "connection_not_established",
        ),
        (
            "Post \"https://api.github.com/repos/o/r/issues\": proxyconnect tcp: dial tcp 127.0.0.1:3128: connect: connection refused\n",
            "connection_not_established",
        ),
        (
            "Post \"https://api.github.com/repos/o/r/issues\": net/http: TLS handshake timeout\n",
            "tls_handshake",
        ),
        (
            "Post \"https://api.github.com/repos/o/r/issues\": tls: failed to verify certificate: x509: certificate signed by unknown authority\n",
            "tls_handshake",
        ),
    ] {
        let unsent = classify_github_unsent_request(&api, true, Some(1), stderr.as_bytes())
            .unwrap_or_else(|| panic!("{stderr:?} never connected"));
        assert_eq!(unsent["evidence"]["signature"], signature, "{stderr:?}");
        assert_eq!(unsent["recovery"], "retry");
    }
}

#[test]
fn gh_failures_that_may_follow_a_sent_request_stay_unknown() {
    let api = gh_args(&["api", "-X", "POST", "repos/o/r/issues", "-f", "title=x"]);
    for stderr in [
        // The request was written; the answer never arrived.
        "Post \"https://api.github.com/repos/o/r/issues\": read tcp 10.0.0.2:51234->140.82.112.6:443: read: connection reset by peer\n",
        "Post \"https://api.github.com/repos/o/r/issues\": net/http: timeout awaiting response headers\n",
        "Post \"https://api.github.com/repos/o/r/issues\": context deadline exceeded (Client.Timeout exceeded while awaiting headers)\n",
        "Post \"https://api.github.com/repos/o/r/issues\": EOF\n",
        "Post \"https://api.github.com/repos/o/r/issues\": local error: tls: bad record MAC\n",
        // A status means a server answered.
        "gh: Bad Gateway (HTTP 502)\ndial tcp 140.82.112.6:443: connect: connection refused\n",
        "simulated ambiguous failure\n",
    ] {
        assert!(
            classify_github_unsent_request(&api, true, Some(1), stderr.as_bytes()).is_none(),
            "{stderr:?} may follow a sent request"
        );
    }
    let dns = b"error connecting to api.github.com\ncheck your internet connection or https://githubstatus.com\n";
    // More than one request: the one that failed may follow a mutation that
    // landed.
    for args in [
        gh_args(&["pr", "comment", "7", "--body", "x"]),
        gh_args(&["pr", "merge", "7", "--squash"]),
        gh_args(&["api", "--paginate", "-X", "POST", "repos/o/r/issues"]),
    ] {
        assert!(
            classify_github_unsent_request(&args, true, Some(1), dns).is_none(),
            "{args:?}"
        );
    }
    // Every spelling that may paginate is more than one request; only an
    // explicit `--paginate=false` is not.
    for flag in ["--paginate=true", "--paginate=1", "--slurp", "--slurp=true"] {
        let args = gh_args(&["api", flag, "-X", "POST", "repos/o/r/issues"]);
        assert!(
            classify_github_unsent_request(&args, true, Some(1), dns).is_none(),
            "{flag} may paginate"
        );
    }
    let explicit_single = gh_args(&["api", "--paginate=false", "-X", "POST", "repos/o/r/issues"]);
    assert!(classify_github_unsent_request(&explicit_single, true, Some(1), dns).is_some());
    // A truncated stderr is a prefix and proves nothing.
    assert!(classify_github_unsent_request_if_complete(&api, true, Some(1), dns, true).is_none());
    // A process that did not exit with gh's generic error status.
    assert!(classify_github_unsent_request(&api, true, None, dns).is_none());
    assert_eq!(
        failed_remote_write_outcome(OperationStatus::OutcomeUnknown, &serde_json::json!({})),
        "remote_write_outcome_unknown"
    );
}

#[test]
fn trace2_time_parses_as_microseconds_of_the_day() {
    let time = |text: &str| trace2_time_of_day_us(Some(&serde_json::json!(text)));
    assert_eq!(time("2026-11-12T00:00:01.000002Z"), Some(1_000_002));
    assert_eq!(time("2026-11-12T21:33:06.4Z"), Some(77_586_400_000));
    assert_eq!(time("2026-11-12T00:00:01Z"), Some(1_000_000));
    assert_eq!(time("2026-11-12T00:00:01.x1Z"), None);
    assert_eq!(time("21:33:06"), None);
}

#[test]
fn remote_git_detection_ignores_global_checkout_options() {
    assert_eq!(
        git_operation_kind(&args(&["-C", "/tmp/checkout", "push", "origin", "main"])),
        GitOperationKind::Remote
    );
    assert_eq!(
        git_operation_kind(&args(&["-C", "/tmp/checkout", "rebase", "main"])),
        GitOperationKind::Local
    );
}

#[test]
fn git_global_options_are_skipped_before_the_subcommand() {
    for command in [
        args(&["-c", "core.fsmonitor=true", "push"]),
        args(&["-c", "core.fsmonitor=true", "-C", "/tmp/checkout", "push"]),
        args(&["--git-dir", "/tmp/checkout/.git", "push"]),
        args(&["--git-dir=/tmp/checkout/.git", "push"]),
        args(&["--work-tree", "/tmp/checkout", "push"]),
        args(&["--namespace", "namespace", "push"]),
        args(&["--super-prefix", "prefix", "push"]),
        args(&["--config-env", "http.proxy=HTTPS_PROXY", "push"]),
    ] {
        assert_eq!(classify_git(&command), Some(OperationEffect::Write));
        assert_eq!(git_operation_kind(&command), GitOperationKind::Remote);
    }
    assert_eq!(
        classify_git(&args(&["--git-dir"])),
        None,
        "a missing global-option value must not be mistaken for a subcommand"
    );
    assert_eq!(
        git_operation_kind(&args(&["--unknown-global-option", "push"])),
        GitOperationKind::Unknown
    );
}

#[test]
fn redaction_keeps_audit_shape_without_secret_values() {
    let value = redacted_command(
        OperationProvider::Github,
        &args(&["secret", "set", "TOKEN", "--body", "super-secret"]),
    )
    .unwrap();
    assert!(value.contains("[REDACTED]"));
    assert!(!value.contains("super-secret"));
}

#[test]
fn a_github_setting_is_journaled_without_its_value() {
    let journaled = |argv: &[&str]| -> Vec<String> {
        let value = redacted_command(OperationProvider::Github, &args(argv)).unwrap();
        assert!(!value.contains("hunter2"), "{argv:?}: {value}");
        serde_json::from_str(&value).unwrap()
    };
    for command in ["secret", "variable"] {
        for (value, kept) in [
            (&["-b", "hunter2"][..], &["-b", "[REDACTED]"][..]),
            (&["-bhunter2"], &["-b[REDACTED]"]),
            (&["-b=hunter2"], &["-b=[REDACTED]"]),
            (&["--body", "hunter2"], &["--body", "[REDACTED]"]),
            (&["--body=hunter2"], &["--body=[REDACTED]"]),
            (&["-b", "-hunter2"], &["-b", "[REDACTED]"]),
            (&["hunter2"], &["[REDACTED]"]),
            (&["--unknown", "hunter2"], &["--unknown", "[REDACTED]"]),
        ] {
            let mut argv = vec![command, "-R", "o/r", "set", "NAME", "--no-store"];
            argv.extend(value);
            argv.extend(["--env", "prod", "-oacme"]);
            let mut expected = vec!["gh", command, "-R", "o/r", "set", "NAME", "--no-store"];
            expected.extend(kept);
            expected.extend(["--env", "prod", "-oacme"]);
            assert_eq!(journaled(&argv), expected);
        }
    }
}

#[test]
fn short_github_text_flags_are_redacted_like_their_long_forms() {
    for (argv, expected) in [
        (
            &["pr", "create", "-t", "private", "-bprivate", "-B", "main"][..],
            &["-t", "[REDACTED]", "-b[REDACTED]", "-B", "main"][..],
        ),
        (
            &["api", "repos/o/r/x", "-fkey=private", "-Fkey=private"],
            &["repos/o/r/x", "-f[REDACTED]", "-F[REDACTED]"],
        ),
        (
            &["release", "create", "-n", "private", "v1"],
            &["create", "-n", "[REDACTED]", "v1"],
        ),
        (
            &["label", "edit", "-dprivate\u{e9}", "bug"],
            &["edit", "-d[REDACTED]", "bug"],
        ),
        // Switches here: the argument after them must stay readable.
        (&["pr", "merge", "-d", "12"], &["merge", "-d", "12"]),
        (&["pr", "create", "-d", "-B", "x"], &["-d", "-B", "x"]),
    ] {
        let value = redacted_command(OperationProvider::Github, &args(argv)).unwrap();
        let stored: Vec<String> = serde_json::from_str(&value).unwrap();
        assert!(!value.contains("private"), "{value}");
        assert!(stored.ends_with(&args(expected)), "{value}");
    }
}

#[test]
fn review_thread_journal_retains_scope_inputs_and_redacts_the_reply_body() {
    let args = review_thread_api(
        crate::gh_ref_guard::REVIEW_THREAD_REPLY_QUERY,
        "PRRT_kwDOabc",
        Some("private inline reply"),
    );
    let value = redacted_command(OperationProvider::Github, &args).unwrap();
    assert!(value.contains(crate::gh_ref_guard::REVIEW_THREAD_REPLY_QUERY));
    assert!(value.contains("threadId=PRRT_kwDOabc"));
    assert!(!value.contains("private inline reply"));

    let stored: Vec<String> = serde_json::from_str(&value).unwrap();
    let expected_scope = crate::gh_ref_guard::review_thread_resource_scope(&args).unwrap();
    assert_eq!(
        resource_lock_scope(OperationProvider::Github, &stored[1..]).as_deref(),
        Some(expected_scope.as_str()),
        "a journaled operation must recompute its exact thread scope after restart"
    );
}

fn assert_redacted(provider: OperationProvider, argv: &[&str], kept: &[&str], secret: &str) {
    let value = redacted_command(provider, &args(argv)).unwrap();
    assert!(!value.contains(secret), "{value} leaks {secret}");
    assert!(value.contains("[REDACTED]"), "{value}");
    for fragment in kept {
        assert!(value.contains(fragment), "{value} lost {fragment}");
    }
}

#[test]
fn redaction_hides_git_extraheader_config_values() {
    // Separated `-c key=value`, mixed-case key.
    assert_redacted(
        OperationProvider::Git,
        &[
            "-c",
            "http.extraHeader=AUTHORIZATION: bearer s3cr3t",
            "push",
            "origin",
            "main",
        ],
        &["\"-c\"", "http.extraHeader=[REDACTED]", "push", "origin"],
        "s3cr3t",
    );
    // URL-scoped key.
    assert_redacted(
        OperationProvider::Git,
        &[
            "-c",
            "http.https://github.com/.extraheader=Basic s3cr3t",
            "fetch",
        ],
        &["http.https://github.com/.extraheader=[REDACTED]", "fetch"],
        "s3cr3t",
    );
    // Joined `-ckey=value`.
    assert_redacted(
        OperationProvider::Git,
        &["-chttp.extraheader=Authorization: token s3cr3t", "push"],
        &["-chttp.extraheader=[REDACTED]"],
        "s3cr3t",
    );
}

#[test]
fn redaction_hides_credential_named_config_values() {
    assert_redacted(
        OperationProvider::Git,
        &["-c", "credential.helper.token=s3cr3t", "push"],
        &["credential.helper.token=[REDACTED]"],
        "s3cr3t",
    );
    assert_redacted(
        OperationProvider::Git,
        &["-c", "remote.origin.password=s3cr3t", "push"],
        &["remote.origin.password=[REDACTED]"],
        "s3cr3t",
    );
    // `--config-env`, separated and joined.
    assert_redacted(
        OperationProvider::Git,
        &["--config-env", "http.extraheader=S3CR3T_ENV", "push"],
        &["\"--config-env\"", "http.extraheader=[REDACTED]"],
        "S3CR3T_ENV",
    );
    assert_redacted(
        OperationProvider::Git,
        &["--config-env=http.authorization=S3CR3T_ENV", "push"],
        &["--config-env=http.authorization=[REDACTED]"],
        "S3CR3T_ENV",
    );
    // Harmless configuration stays readable.
    let value = redacted_command(
        OperationProvider::Git,
        &args(&["-c", "core.quotepath=false", "push"]),
    )
    .unwrap();
    assert!(value.contains("core.quotepath=false"), "{value}");
}

#[test]
fn redaction_hides_github_credential_header_values() {
    // Separated `-H`.
    assert_redacted(
        OperationProvider::Github,
        &["api", "-H", "Authorization: token s3cr3t", "repos/o/r"],
        &["\"-H\"", "Authorization: [REDACTED]", "repos/o/r"],
        "s3cr3t",
    );
    // Separated `--header`, Proxy-Authorization.
    assert_redacted(
        OperationProvider::Github,
        &[
            "api",
            "--header",
            "Proxy-Authorization: Basic s3cr3t",
            "user",
        ],
        &["\"--header\"", "Proxy-Authorization: [REDACTED]"],
        "s3cr3t",
    );
    // Joined `--header=` with a token-named header.
    assert_redacted(
        OperationProvider::Github,
        &["api", "--header=X-Api-Token: s3cr3t", "user"],
        &["--header=X-Api-Token: [REDACTED]"],
        "s3cr3t",
    );
    // Joined `-H`.
    assert_redacted(
        OperationProvider::Github,
        &["api", "-Hauthorization: bearer s3cr3t", "user"],
        &["-Hauthorization: [REDACTED]"],
        "s3cr3t",
    );
    // Non-credential headers stay readable.
    let value = redacted_command(
        OperationProvider::Github,
        &args(&["api", "-H", "Accept: application/vnd.github+json", "user"]),
    )
    .unwrap();
    assert!(
        value.contains("Accept: application/vnd.github+json"),
        "{value}"
    );
}

fn journaled(provider: OperationProvider, argv: &[&str]) -> Vec<String> {
    let value = redacted_command(provider, &args(argv)).unwrap();
    assert!(!value.contains("s3cr3t"), "{argv:?}: {value}");
    serde_json::from_str::<Vec<String>>(&value).unwrap()[1..].to_vec()
}

#[test]
fn a_value_behind_bundled_switches_is_redacted() {
    for (argv, expected) in [
        (
            &["api", "x", "-if", "token=s3cr3t"][..],
            &["api", "x", "-if", "[REDACTED]"][..],
        ),
        (
            &["api", "x", "-ifkey=s3cr3t"],
            &["api", "x", "-if[REDACTED]"],
        ),
        (
            &["api", "x", "-iH", "Cookie: s3cr3t"],
            &["api", "x", "-iH", "Cookie: [REDACTED]"],
        ),
        (
            &["pr", "create", "-db", "s3cr3t", "-B", "main"],
            &["pr", "create", "-db", "[REDACTED]", "-B", "main"],
        ),
        // `-f` is `--fill` here: it must not swallow the flag after it.
        (
            &["pr", "create", "-f", "-b", "s3cr3t"],
            &["pr", "create", "-f", "-b", "[REDACTED]"],
        ),
        (
            &["-R", "o/r", "pr", "review", "-ab", "s3cr3t"],
            &["-R", "o/r", "pr", "review", "-ab", "[REDACTED]"],
        ),
        // Nothing to hide: the call stays readable.
        (
            &["api", "x", "-iXPOST", "-i"],
            &["api", "x", "-iXPOST", "-i"],
        ),
        (&["pr", "merge", "-ds", "12"], &["pr", "merge", "-ds", "12"]),
        (
            &["pr", "create", "-H", "owner:branch"],
            &["pr", "create", "-H", "owner:branch"],
        ),
    ] {
        assert_eq!(journaled(OperationProvider::Github, argv), expected);
    }
}

#[test]
fn headers_are_hidden_unless_known_to_be_plain() {
    for (header, expected) in [
        ("Cookie: s3cr3t", "Cookie: [REDACTED]"),
        ("X-Api-Key: s3cr3t", "X-Api-Key: [REDACTED]"),
        ("s3cr3t", "[REDACTED]"),
        ("Content-Type: text/plain", "Content-Type: text/plain"),
        (
            "X-GitHub-Api-Version: 2022-11-28",
            "X-GitHub-Api-Version: 2022-11-28",
        ),
    ] {
        assert_eq!(
            journaled(OperationProvider::Github, &["api", "-H", header, "user"]),
            ["api", "-H", expected, "user"]
        );
    }
}

#[test]
fn credentials_inside_urls_are_redacted() {
    for (setting, expected) in [
        (
            "url.https://x-access-token:s3cr3t@github.com/.insteadOf=https://github.com/",
            "url.https://[REDACTED]@github.com/.insteadOf=https://github.com/",
        ),
        (
            "http.proxy=http://user:s3cr3t=/x@proxy:8080",
            "http.proxy=http://[REDACTED]@proxy:8080",
        ),
        (
            "credential.helper=!echo password=s3cr3t",
            "credential.helper=[REDACTED]",
        ),
        (
            "url.ssh://git@github.com/.insteadOf=https://github.com/",
            "url.ssh://git@github.com/.insteadOf=https://github.com/",
        ),
    ] {
        assert_eq!(
            journaled(OperationProvider::Git, &["-c", setting, "push"]),
            ["-c", expected, "push"]
        );
    }
    let endpoint = "repos/o/r/pulls/7/comments?access_token=s3cr3t&per_page=5";
    let stored = journaled(OperationProvider::Github, &["api", endpoint]);
    assert_eq!(
        stored,
        [
            "api",
            "repos/o/r/pulls/7/comments?access_token=[REDACTED]&per_page=5"
        ]
    );
    assert_eq!(
        resource_lock_scope(OperationProvider::Github, &stored).as_deref(),
        Some("pull/7/comments"),
        "a journaled call must still name its lock scope"
    );
    assert_eq!(
        journaled(
            OperationProvider::Git,
            &["push", "https://host/r.git?private_token=s3cr3t"]
        ),
        ["push", "https://host/r.git?private_token=[REDACTED]"]
    );
}

#[test]
fn github_target_cannot_be_overridden_after_the_broker_boundary() {
    let err = crate::resolve_github_target(
        "owner/repo",
        &args(&["pr", "merge", "12", "--repo", "other/repo"]),
    )
    .unwrap_err();
    assert!(err.to_string().contains("second repository target"));
}

#[test]
fn destructive_branch_targets_name_session_branches() {
    let git = |args: &[&str]| {
        destructive_branch_targets(
            OperationProvider::Git,
            &args
                .iter()
                .map(|arg| (*arg).to_string())
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(git(&["push", "origin", ":agent/a"]), ["agent/a"]);
    assert_eq!(
        git(&["push", "-o", "ci.skip", "origin", "--delete", "agent/a"]),
        ["agent/a"]
    );
    assert_eq!(
        git(&["push", "--force", "origin", "+HEAD:refs/heads/agent/a"]),
        ["agent/a"]
    );
    assert_eq!(
        git(&["-C", "x", "branch", "-D", "agent/a", "agent/b"]),
        ["agent/a", "agent/b"]
    );
    assert_eq!(git(&["branch", "-dr", "origin/agent/a"]), ["agent/a"]);
    assert_eq!(
        git(&["update-ref", "-d", "refs/remotes/origin/agent/a"]),
        ["agent/a"]
    );
    assert!(git(&["reset", "--hard", "HEAD~1"]).is_empty());
    // gh commands are resolved by `gh_ref_guard`, not by argument matching.
    assert!(
        destructive_branch_targets(
            OperationProvider::Github,
            &["api", "-X", "DELETE", "repos/o/n/git/refs/heads/agent/a"]
                .iter()
                .map(|arg| (*arg).to_string())
                .collect::<Vec<_>>(),
        )
        .is_empty()
    );
}

#[test]
fn only_deleted_or_forced_push_destinations_are_rewrites() {
    let rewritten = |args: &[&str]| {
        git_rewritten_branches(
            &args
                .iter()
                .map(|arg| (*arg).to_string())
                .collect::<Vec<_>>(),
        )
    };
    // A plain fast-forward to main is an advance, the deletion a rewrite.
    assert_eq!(
        rewritten(&["push", "origin", "HEAD:refs/heads/main", ":refs/heads/old"]),
        ["old"]
    );
    assert_eq!(
        rewritten(&["push", "origin", "+HEAD:refs/heads/main"]),
        ["main"]
    );
    for force in [
        "--force",
        "-f",
        "--force-with-lease",
        "--force-with-lease=main",
    ] {
        assert_eq!(
            rewritten(&["push", force, "origin", "HEAD:refs/heads/main"]),
            ["main"],
            "{force}"
        );
    }
    assert_eq!(rewritten(&["push", "origin", "--delete", "main"]), ["main"]);
    // Git completes `heads/main` to `refs/heads/main`.
    for argv in [
        &["push", "origin", "+HEAD:heads/main"][..],
        &["push", "--force", "origin", "HEAD:heads/main"],
        &["push", "origin", ":heads/main"],
        &["push", "origin", "--delete", "heads/main"],
    ] {
        assert_eq!(rewritten(argv), ["main"], "{argv:?}");
    }
    assert!(git_push_branch_targets(&args(&["push", "origin", "+HEAD:heads/"])).is_err());
    assert!(rewritten(&["update-ref", "refs/heads/main", "abc"]).contains(&"main".to_string()));
    assert_eq!(rewritten(&["branch", "-D", "main"]), ["main"]);
}

#[test]
fn push_targets_parse_remote_aliases_urls_and_namespace_destinations() {
    let targets = |argv: &[&str]| {
        git_push_branch_targets(&args(argv))
            .unwrap()
            .unwrap_or_default()
    };
    for argv in [
        &["push", "origin", "+HEAD:refs/heads/main"][..],
        &["push", "ssh://git@example.test/repo.git", "+HEAD:main"][..],
        &[
            "push",
            "--repo",
            "ssh://git@example.test/repo.git",
            "origin",
            "+HEAD:main",
        ][..],
        &[
            "push",
            "--repo=ssh://git@example.test/repo.git",
            "origin",
            "+HEAD:main",
        ][..],
    ] {
        assert_eq!(targets(argv).rewrite, ["main"], "{argv:?}");
    }
    assert!(
        destructive_branch_targets(
            OperationProvider::Git,
            &args(&["push", "origin", "+HEAD:refs/remotes/origin/main"]),
        )
        .is_empty(),
        "remote-tracking refs are not remote branch heads"
    );
    assert!(
        destructive_branch_targets(
            OperationProvider::Git,
            &args(&["push", "origin", "+HEAD:refs/tags/main"]),
        )
        .is_empty(),
        "tags are not branch heads"
    );
}

#[test]
fn push_targets_reject_implicit_and_set_expanding_ref_selection() {
    for argv in [
        &["push", "origin"][..],
        &["push"][..],
        &["push", "--all", "origin"][..],
        &["push", "--branches", "origin"][..],
        &["push", "--mirror", "origin"][..],
        &["push", "--prune", "origin", "main"][..],
        &["push", "origin", "refs/heads/*:refs/heads/*"][..],
        &["push", "origin", "+HEAD:"][..],
        &["push", "origin", "HEAD"][..],
        &["push", "--unknown-option", "origin", "main"][..],
    ] {
        assert!(
            git_push_branch_targets(&args(argv)).is_err(),
            "{argv:?} must fail closed"
        );
    }
}

fn push_shape(args: &[&str]) -> Option<PushShape> {
    classify_push(
        &args
            .iter()
            .map(|arg| (*arg).to_string())
            .collect::<Vec<_>>(),
    )
}

fn push_kind(args: &[&str]) -> Option<PushKind> {
    push_shape(args).map(|shape| shape.kind)
}

#[test]
fn push_kind_recognises_deletions_by_flag_and_by_empty_source() {
    assert_eq!(
        push_kind(&["push", "origin", "--delete", "feature"]),
        Some(PushKind::DeleteOnly)
    );
    assert_eq!(
        push_kind(&["push", "-d", "origin", "a", "b"]),
        Some(PushKind::DeleteOnly)
    );
    assert_eq!(
        push_kind(&["push", "origin", ":refs/heads/feature", "+:old"]),
        Some(PushKind::DeleteOnly)
    );
    assert_eq!(
        push_kind(&["-C", "/tmp/x", "push", "origin", ":feature"]),
        Some(PushKind::DeleteOnly)
    );
    assert_eq!(
        push_shape(&["push", "origin", "--delete", "a", "b"])
            .unwrap()
            .refs,
        vec!["a".to_string(), "b".to_string()]
    );
}

#[test]
fn push_kind_classifies_updates_and_mixed_pushes() {
    assert_eq!(
        push_kind(&["push", "origin", "HEAD:refs/heads/main"]),
        Some(PushKind::Update)
    );
    assert_eq!(
        push_kind(&["push", "--force-with-lease", "-u", "origin", "+src:dst"]),
        Some(PushKind::Update)
    );
    assert_eq!(
        push_kind(&["push", "origin", "main", ":old"]),
        Some(PushKind::Mixed)
    );
}

#[test]
fn push_kind_falls_back_to_mixed_when_the_shape_is_uncertain() {
    for args in [
        &["push", "origin"][..],
        &["push"],
        &["push", "--all", "origin"],
        &["push", "--mirror", "origin"],
        &["push", "--prune", "origin", ":x"],
        &["push", "--unknown-option", "origin", ":x"],
        &["push", "-dq", "origin", "x"],
        &["push", "origin", ":"],
        &["push", "--delete", "origin", "a:b"],
        &["push", "-o"],
    ] {
        assert_eq!(push_kind(args), Some(PushKind::Mixed), "{args:?}");
    }
    assert_eq!(push_kind(&["fetch", "origin"]), None);
}

#[test]
fn fetch_completion_journal_survives_minimal_unknown_transition() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("broker.db");
    drop(crate::BrokerStore::open(&database).unwrap());
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection.execute_batch("INSERT INTO sessions (id, worktree_path, branch, origin, status, created_at, updated_at, last_activity_at) VALUES (37, '/repo/one', 'agent/one', 'adopted', 'active', 1, 1, 1);").unwrap();
    drop(connection);
    let mut store = crate::BrokerStore::open(&database).unwrap();
    let operation = store
        .create_coordinated_operation(&crate::NewCoordinatedOperation {
            session_id: 37,
            provider: OperationProvider::Git,
            repository: "owner/repo".into(),
            scope: "fetch".into(),
            effect: OperationEffect::Write,
            authorization_reason: Some("test".into()),
            command_json: "[\"git\",\"fetch\"]".into(),
            pid: std::process::id() as i64,
            host_operation_id: None,
            identity_provenance: crate::OperationIdentityProvenance::VerifiedCanonical,
        })
        .unwrap();
    let proof = json!({"schema_version": 1, "operation_id": operation.id,
        "completion": {"pid": 123, "success": true, "exit_code": 0}});
    store
        .transition_coordinated_operation(
            operation.id,
            OperationStatus::Running,
            None,
            Some(&json!({"fetch_reconciliation": proof, "stderr": "old output"}).to_string()),
        )
        .unwrap();
    let unknown = store
        .transition_coordinated_operation(
            operation.id,
            OperationStatus::OutcomeUnknown,
            None,
            Some(r#"{"reason":"process_ended_without_outcome"}"#),
        )
        .unwrap();
    let details: serde_json::Value =
        serde_json::from_str(unknown.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(details["fetch_reconciliation"], proof);
    assert_eq!(details["reason"], "process_ended_without_outcome");
    assert!(details.get("stderr").is_none());
    assert!(
        !store
            .record_fetch_observation(operation.id, r#"{"schema_version":1}"#)
            .unwrap(),
        "late observations cannot resurrect an unknown or reconciled operation"
    );
    assert_eq!(
        store
            .coordinated_operation(operation.id)
            .unwrap()
            .unwrap()
            .status,
        OperationStatus::OutcomeUnknown
    );
}

#[test]
fn exact_fetch_profile_validates_git_config_and_observes_exact_refs() {
    let (root, target) = push_fixture();
    let args = git_scopes::canonical_fetch_args("origin", "main").unwrap();
    let deadline = AdmissionDeadline::start(QueueWait::Seconds(10));
    git_scopes::validate_repository(
        root.path(),
        &args,
        deadline,
        &target.coordination_key,
        false,
    )
    .unwrap();
    let oid = crate::GitRepo::discover(root.path())
        .unwrap()
        .resolve_ref("HEAD")
        .unwrap();
    let output = Command::new("git")
        .current_dir(root.path())
        .args(["update-ref", "refs/remotes/origin/main", &oid])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        git_scopes::observe_ref(
            root.path(),
            "refs/remotes/origin/main",
            deadline,
            &target.coordination_key
        )
        .unwrap(),
        Some(oid)
    );
    assert_eq!(
        git_scopes::observe_ref(
            root.path(),
            "refs/remotes/origin/absent",
            deadline,
            &target.coordination_key
        )
        .unwrap(),
        None
    );
    let output = Command::new("git")
        .current_dir(root.path())
        .args([
            "config",
            "--add",
            "remote.origin.fetch",
            "+refs/heads/*:refs/heads/*",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(
        git_scopes::validate_repository(
            root.path(),
            &args,
            deadline,
            &target.coordination_key,
            false
        )
        .is_err(),
        "a second expanding refmap must force the wide lane"
    );
}

#[test]
fn effective_hooks_path_allows_irrelevant_pre_push_but_refuses_reference_transaction() {
    let (root, target) = push_fixture();
    let hooks = root.path().join("custom-hooks");
    std::fs::create_dir(&hooks).unwrap();
    std::fs::write(hooks.join("pre-push"), "#!/bin/sh\nexit 0\n").unwrap();
    let config = Command::new("git")
        .current_dir(root.path())
        .args(["config", "core.hooksPath", "custom-hooks"])
        .output()
        .unwrap();
    assert!(config.status.success());
    let args = git_scopes::canonical_fetch_args("origin", "main").unwrap();
    let deadline = AdmissionDeadline::start(QueueWait::Seconds(10));
    git_scopes::validate_repository(
        root.path(),
        &args,
        deadline,
        &target.coordination_key,
        false,
    )
    .unwrap();
    std::fs::write(hooks.join("reference-transaction"), "#!/bin/sh\nexit 0\n").unwrap();
    assert!(
        git_scopes::validate_repository(
            root.path(),
            &args,
            deadline,
            &target.coordination_key,
            false
        )
        .is_err()
    );
}

/// A strict push to a configured remote name is widened by a pre-push hook
/// only when the push is not the caller's own session branch (or the
/// repository opted out); a mirror or push URL always widens it, while a fetch
/// ignores both.
#[test]
fn strict_named_push_profile_follows_session_hooks_and_push_configuration() {
    let (root, target) = push_fixture();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .current_dir(root.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}");
    };
    let hooks = root.path().join("custom-hooks");
    std::fs::create_dir(&hooks).unwrap();
    std::fs::write(hooks.join("pre-push"), "#!/bin/sh\nexit 0\n").unwrap();
    git(&["config", "core.hooksPath", "custom-hooks"]);
    let push = git_scopes::strict_push_args("origin", &"c".repeat(40), "refs/heads/agent/a");
    let fetch = git_scopes::canonical_fetch_args("origin", "main").unwrap();
    let deadline = AdmissionDeadline::start(QueueWait::Seconds(10));
    let key = &target.coordination_key;
    assert!(git_scopes::validate_repository(root.path(), &push, deadline, key, false).is_err());
    git_scopes::validate_repository(root.path(), &push, deadline, key, true).unwrap();
    git(&[
        "config",
        "remote.origin.pushurl",
        "https://example.test/other.git",
    ]);
    assert!(git_scopes::validate_repository(root.path(), &push, deadline, key, true).is_err());
    git_scopes::validate_repository(root.path(), &fetch, deadline, key, false).unwrap();
    git(&["config", "--unset", "remote.origin.pushurl"]);
    git(&["config", "remote.origin.mirror", "true"]);
    assert!(git_scopes::validate_repository(root.path(), &push, deadline, key, true).is_err());
    git_scopes::validate_repository(root.path(), &fetch, deadline, key, false).unwrap();
}

/// Only a commit in the session's own linked worktree, on the session's own
/// branch, without a `reference-transaction` hook, proves a branch lane. The
/// main checkout (plain cwd, no `-C`) stays repository-wide.
#[test]
fn session_commit_profile_refuses_the_main_checkout_and_reference_transaction_hooks() {
    let root = tempfile::tempdir().unwrap();
    let main = root.path().join("main");
    std::fs::create_dir(&main).unwrap();
    let git = |cwd: &Path, args: &[&str]| {
        let output = Command::new("git")
            .current_dir(cwd)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}");
    };
    git(&main, &["init", "-q", "-b", "main"]);
    git(&main, &["commit", "-q", "--allow-empty", "-m", "init"]);
    let linked = root.path().join("linked");
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "agent/a",
            linked.to_str().unwrap(),
            "main",
        ],
    );
    let deadline = AdmissionDeadline::start(QueueWait::Seconds(10));
    let check = |cwd: &Path, worktree: &Path, branch: &str| {
        git_scopes::validate_session_commit(cwd, &main, worktree, branch, deadline, "local:test")
    };
    assert_eq!(
        check(&linked, &linked, "agent/a").unwrap(),
        "refs/heads/agent/a"
    );
    assert!(check(&main, &main, "main").is_err(), "main checkout");
    assert!(
        check(&main, &linked, "agent/a").is_err(),
        "plain cwd in main"
    );
    assert!(
        check(&linked, &linked, "agent/b").is_err(),
        "foreign branch"
    );
    let hooks = root.path().join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    std::fs::write(hooks.join("pre-commit"), "#!/bin/sh\nexit 0\n").unwrap();
    git(
        &main,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    );
    assert!(
        check(&linked, &linked, "agent/a").is_ok(),
        "a pre-commit hook alone keeps the branch lane"
    );
    std::fs::write(hooks.join("reference-transaction"), "#!/bin/sh\nexit 0\n").unwrap();
    assert!(
        check(&linked, &linked, "agent/a").is_err(),
        "a reference-transaction hook widens a commit like a fetch or push"
    );
}

#[test]
fn common_git_lane_identity_is_invariant_under_symlinked_checkout() {
    let (root, _) = push_fixture();
    let alias_parent = tempfile::tempdir().unwrap();
    let alias = alias_parent.path().join("checkout-alias");
    std::os::unix::fs::symlink(root.path(), &alias).unwrap();
    assert_eq!(
        git_scopes::common_lock_key(root.path()).unwrap(),
        git_scopes::common_lock_key(&alias).unwrap()
    );
}

#[test]
fn strict_profiles_refuse_effective_url_rewrites() {
    let (root, target) = push_fixture();
    let config = Command::new("git")
        .current_dir(root.path())
        .args([
            "config",
            "url.ext::helper.insteadOf",
            "https://example.test/",
        ])
        .output()
        .unwrap();
    assert!(config.status.success());
    let args = git_scopes::canonical_fetch_args("origin", "main").unwrap();
    assert!(
        git_scopes::validate_repository(
            root.path(),
            &args,
            AdmissionDeadline::start(QueueWait::Seconds(10)),
            &target.coordination_key,
            false,
        )
        .is_err()
    );
}

#[test]
fn completed_fetch_reconciles_only_with_actual_child_and_fresh_matching_refs() {
    let (root, target) = push_fixture();
    let host = tempfile::tempdir().unwrap();
    let options = crate::BrokerOpenOptions::default()
        .with_host_state_dir(host.path().join("state"))
        .with_host_cache_dir(host.path().join("cache"))
        .with_host_operation_database(host.path().join("operations.db"))
        .with_worktree_root(host.path().join("worktrees"))
        .with_collaboration_state(host.path().join("collaboration"));
    let mut broker = Broker::open_with_options(root.path(), options).unwrap();
    let connection =
        rusqlite::Connection::open(crate::broker_db_path(root.path()).unwrap()).unwrap();
    connection.execute("INSERT INTO sessions (id, worktree_path, branch, origin, status, created_at, updated_at, last_activity_at) VALUES (37, ?1, 'main', 'adopted', 'active', 1, 1, 1)", [root.path().to_str().unwrap()]).unwrap();
    drop(connection);
    let push = Command::new("git")
        .current_dir(root.path())
        .args(["push", "origin", "HEAD:refs/heads/main"])
        .output()
        .unwrap();
    assert!(push.status.success());
    // Remove opportunistic tracking state so the pre/post evidence differs.
    let delete = Command::new("git")
        .current_dir(root.path())
        .args(["update-ref", "-d", "refs/remotes/origin/main"])
        .output()
        .unwrap();
    assert!(delete.status.success());
    let args = git_scopes::canonical_fetch_args("origin", "main").unwrap();
    let deadline = AdmissionDeadline::start(QueueWait::Seconds(15));
    let report = broker
        .run_coordinated_operation_with_wait(
            CoordinatedCommand {
                session_id: 37,
                provider: OperationProvider::Git,
                repository: None,
                resolved_target: Some(target.clone()),
                scope: None,
                declared_effect: None,
                destructive_confirmed: false,
                cross_session: None,
                ref_write_acknowledged: false,
                authorization_reason: Some("exercise real fetch journaling".into()),
                args,
            },
            QueueWait::Seconds(15),
        )
        .unwrap();
    assert!(report.ok());
    let operation = report.operation;
    let persisted: serde_json::Value =
        serde_json::from_str(operation.details_json.as_deref().unwrap()).unwrap();
    let journal: git_scopes::FetchJournal =
        serde_json::from_value(persisted["fetch_reconciliation"].clone()).unwrap();
    assert!(
        journal.proves_provider_completion(),
        "production path must persist actual child completion"
    );
    let host_id = operation
        .host_operation_id
        .as_ref()
        .expect("production remote write has a host row");
    let host_database = host.path().join("operations.db");
    assert_eq!(
        crate::host_operation(&host_database, host_id)
            .unwrap()
            .unwrap()
            .status,
        OperationStatus::Succeeded
    );
    // Simulate loss of the terminal parent transitions in both ledgers. The
    // generation/exit witness above came from the real production Child path.
    let host_connection = rusqlite::Connection::open(&host_database).unwrap();
    host_connection
        .execute(
            "UPDATE host_operations SET status='outcome_unknown' WHERE operation_id=?1",
            [host_id],
        )
        .unwrap();
    drop(host_connection);
    let unknown = broker
        .store()
        .transition_coordinated_operation(
            operation.id,
            OperationStatus::OutcomeUnknown,
            None,
            Some(r#"{"reason":"simulated_parent_result_loss"}"#),
        )
        .unwrap();
    let mut missing = unknown.clone();
    missing.details_json = Some("{}".into());
    assert!(!git_scopes::try_reconcile(&mut broker, &missing, root.path(), deadline).unwrap());
    let mut wrong_generation: serde_json::Value =
        serde_json::from_str(unknown.details_json.as_deref().unwrap()).unwrap();
    wrong_generation["fetch_reconciliation"]["common_inode"] = json!(0);
    let mut replaced = unknown.clone();
    replaced.details_json = Some(wrong_generation.to_string());
    assert!(!git_scopes::try_reconcile(&mut broker, &replaced, root.path(), deadline).unwrap());
    let oid = crate::GitRepo::discover(root.path())
        .unwrap()
        .resolve_ref("HEAD")
        .unwrap();
    let delete = Command::new("git")
        .current_dir(root.path())
        .args(["update-ref", "-d", "refs/remotes/origin/main"])
        .output()
        .unwrap();
    assert!(delete.status.success());
    assert!(
        !git_scopes::try_reconcile(&mut broker, &unknown, root.path(), deadline).unwrap(),
        "matching child completion does not excuse ref drift"
    );
    let restore = Command::new("git")
        .current_dir(root.path())
        .args(["update-ref", "refs/remotes/origin/main", &oid])
        .output()
        .unwrap();
    assert!(restore.status.success());
    assert!(git_scopes::try_reconcile(&mut broker, &unknown, root.path(), deadline).unwrap());
    let reconciled = broker
        .store()
        .coordinated_operation(operation.id)
        .unwrap()
        .unwrap();
    assert_eq!(reconciled.status, OperationStatus::ReconciledSucceeded);
    let proof: serde_json::Value =
        serde_json::from_str(reconciled.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(
        proof["reconciliation"]["source"],
        "observed_fetch_completion"
    );
    assert_eq!(proof["reconciliation"]["remote_source"], oid);
    assert_eq!(
        crate::host_operation(&host_database, host_id)
            .unwrap()
            .unwrap()
            .status,
        OperationStatus::ReconciledSucceeded
    );
}

#[test]
fn hook_push_sources_are_pinned_without_changing_force_or_destination_order() {
    let first = "a".repeat(40);
    let second = "b".repeat(40);
    let plan = ExactPushPlan {
        remote: "origin".into(),
        destinations: vec![
            ExactPushDestination {
                destination_ref: "refs/heads/main".into(),
                pre_push_sha: None,
                proposed_sha: first.clone(),
            },
            ExactPushDestination {
                destination_ref: "refs/heads/topic".into(),
                pre_push_sha: None,
                proposed_sha: second.clone(),
            },
        ],
    };
    let args = gh(&[
        "push",
        "--force-with-lease",
        "origin",
        "+main",
        "HEAD:refs/heads/topic",
    ]);
    assert_eq!(
        pin_push_sources(&args, &plan).unwrap(),
        vec![
            "push".to_string(),
            "--force-with-lease".into(),
            "origin".into(),
            format!("+{first}:refs/heads/main"),
            format!("{second}:refs/heads/topic"),
        ]
    );
    assert!(pin_push_sources(&gh(&["push", "origin", "main"]), &plan).is_none());
    assert!(push_sets_upstream(&gh(&["push", "-u", "origin", "main"])));
    assert!(push_sets_upstream(&gh(&["push", "-qu", "origin", "main"])));
    assert!(push_sets_upstream(&gh(&[
        "push",
        "--set-upstream",
        "origin",
        "main"
    ])));
    assert!(!push_sets_upstream(&args));
}

#[test]
fn push_stage_spans_name_only_a_push_stage() {
    let recorder = crate::phase_telemetry::Recorder::default();
    {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        drop(push_stage_span(true, "push_git_process"));
        drop(push_stage_span(false, "push_git_lock_wait"));
    }
    let (_, counts) = recorder.totals();
    assert_eq!(counts.get("push_git_process"), Some(&1));
    assert!(
        !counts.contains_key("push_git_lock_wait"),
        "a fetch or gh write on the same lane names no push stage"
    );
}

#[test]
fn gh_file_arguments_name_only_files_gh_itself_will_read() {
    let files = |argv: &[&str]| gh_file_arguments(&gh(argv));
    let pair = |flag: &str, path: &str| (flag.to_owned(), path.to_owned());
    assert_eq!(
        files(&["pr", "create", "--title", "t", "--body-file", "body.md"]),
        vec![pair("--body-file", "body.md")]
    );
    assert_eq!(
        files(&["-R", "o/r", "pr", "comment", "1", "-F", "c.md"]),
        vec![pair("-F", "c.md")]
    );
    assert_eq!(
        files(&["release", "create", "v1", "--notes-file=notes.md"]),
        vec![pair("--notes-file", "notes.md")]
    );
    assert_eq!(
        files(&[
            "api",
            "--method",
            "POST",
            "repos/o/r/issues",
            "-F",
            "title=plain",
            "-F",
            "body=@body.md",
            "--input",
            "payload.json",
        ]),
        vec![pair("-F", "body.md"), pair("--input", "payload.json")]
    );
    assert_eq!(
        files(&["workflow", "run", "ci.yml", "--field", "config=@c.json"]),
        vec![pair("--field", "c.json")]
    );
    // Standard input, inline values and flags these commands do not read
    // files through are never treated as paths.
    assert!(files(&["pr", "create", "--body-file", "-"]).is_empty());
    assert!(files(&["api", "graphql", "-F", "query=@-"]).is_empty());
    assert!(files(&["api", "graphql", "-f", "query=@q.graphql"]).is_empty());
    assert!(files(&["workflow", "run", "ci.yml", "-F", "ref=main"]).is_empty());
    assert!(files(&["run", "view", "1", "-F", "x"]).is_empty());
    assert!(files(&["pr", "create", "--input", "x"]).is_empty());
}

/// A `gh` argument vector and the `(flag, path)` pairs it must yield.
type FileArgumentCase = (&'static [&'static str], Vec<(String, String)>);

/// `-F` is the body file only under the `pr`, `issue` and `release` actions
/// that take one; under `api` and `workflow` it is a field, and elsewhere it
/// may not exist. The value of another flag is never read as a flag, nothing
/// after `--` is a flag, and `-` is standard input.
#[test]
fn gh_file_arguments_are_subcommand_and_position_aware() {
    let files = |argv: &[&str]| gh_file_arguments(&gh(argv));
    let pair = |flag: &str, path: &str| vec![(flag.to_owned(), path.to_owned())];
    let cases: &[FileArgumentCase] = &[
        // Body files.
        (
            &["pr", "create", "--title", "t", "-F", "b.md"][..],
            pair("-F", "b.md"),
        ),
        (&["pr", "edit", "7", "-F", "b.md"], pair("-F", "b.md")),
        (&["pr", "comment", "7", "-F", "b.md"], pair("-F", "b.md")),
        (&["issue", "create", "-F", "b.md"], pair("-F", "b.md")),
        (&["issue", "edit", "3", "-F", "b.md"], pair("-F", "b.md")),
        (&["issue", "comment", "3", "-F", "b.md"], pair("-F", "b.md")),
        (&["pr", "create", "-Fb.md"], pair("-F", "b.md")),
        (&["pr", "create", "-F=b.md"], pair("-F", "b.md")),
        // A switch that shares a value flag's shorthand does not swallow -F.
        (&["pr", "create", "-f", "-F", "b.md"], pair("-F", "b.md")),
        (
            &["pr", "merge", "7", "-s", "-F", "b.md"],
            pair("-F", "b.md"),
        ),
        (
            &["pr", "review", "7", "-r", "-F", "b.md"],
            pair("-F", "b.md"),
        ),
        // Typed fields.
        (&["api", "graphql", "-F", "body=@b.md"], pair("-F", "b.md")),
        // A literal value of another flag is never a flag.
        (
            &["pr", "create", "--title", "-F", "--body", "x"],
            Vec::new(),
        ),
        (&["pr", "create", "-t", "-F", "-b", "-F"], Vec::new()),
        (&["pr", "create", "--title=-F", "--body", "-F"], Vec::new()),
        (
            &["issue", "comment", "3", "--body", "--body-file"],
            Vec::new(),
        ),
        (&["pr", "close", "7", "-c", "-F"], Vec::new()),
        (&["-R", "-F", "pr", "list"], Vec::new()),
        (&["api", "repos/o/r/issues", "-F", "title=-F"], Vec::new()),
        (
            &["api", "graphql", "-f", "query=-F", "-H", "-F"],
            Vec::new(),
        ),
        // `-F` that is not a body file here.
        (&["pr", "list", "-F", "b.md"], Vec::new()),
        (&["pr", "view", "7", "-F", "b.md"], Vec::new()),
        (&["issue", "close", "3", "-F", "b.md"], Vec::new()),
        (&["repo", "edit", "-F", "b.md"], Vec::new()),
        (&["workflow", "run", "ci.yml", "-F", "ref=main"], Vec::new()),
        // Standard input and everything after `--`.
        (&["pr", "create", "-F", "-"], Vec::new()),
        (&["issue", "create", "--body-file", "-"], Vec::new()),
        (
            &["release", "create", "v1", "--notes-file", "-"],
            Vec::new(),
        ),
        (
            &["pr", "create", "--title", "t", "--", "-F", "b.md"],
            Vec::new(),
        ),
    ];
    for (argv, expected) in cases {
        assert_eq!(&files(argv), expected, "{argv:?}");
    }
}

/// The cases a position-blind or subcommand-blind check refused although
/// `gh` would read no file, next to the ones that must still be refused.
#[test]
fn gh_file_validation_refuses_only_real_missing_files() {
    let dir = tempfile::tempdir().unwrap();
    let check = |argv: &[&str]| validate_gh_file_arguments(&gh(argv), dir.path());
    for argv in [
        &["pr", "create", "--title", "-F", "--body", "missing.md"][..],
        &["pr", "create", "-t", "-F", "-b", "text"],
        &["pr", "list", "-F", "missing.md"],
        &["issue", "close", "3", "-F", "missing.md"],
        &["api", "repos/o/r/issues", "-F", "title=missing.md"],
        &["workflow", "run", "ci.yml", "-F", "ref=missing.md"],
        &["pr", "create", "-F", "-"],
        &["pr", "create", "--", "-F", "missing.md"],
    ] {
        assert!(check(argv).is_ok(), "{argv:?} must not be refused");
    }
    for argv in [
        &["issue", "create", "-F", "missing.md"][..],
        &["pr", "comment", "7", "-F", "missing.md"],
        &["pr", "create", "-Fmissing.md"],
        &["pr", "create", "--title", "-F", "--body-file", "missing.md"],
        &["api", "graphql", "-F", "query=@missing.graphql"],
    ] {
        let error = check(argv).unwrap_err().to_string();
        assert!(error.contains("cannot be read"), "{argv:?}: {error}");
    }
}

#[test]
fn gh_file_validation_refuses_missing_empty_and_directory_paths_only() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("body.md"), "text").unwrap();
    std::fs::write(dir.path().join("empty.md"), "").unwrap();
    std::fs::create_dir(dir.path().join("folder")).unwrap();
    let check = |argv: &[&str]| validate_gh_file_arguments(&gh(argv), dir.path());
    assert!(check(&["pr", "create", "--body-file", "body.md"]).is_ok());
    let absolute = dir.path().join("body.md");
    assert!(check(&["pr", "create", "--body-file", absolute.to_str().unwrap()]).is_ok());
    assert!(check(&["pr", "create", "--body-file", "/dev/null"]).is_ok());
    for (argv, problem) in [
        (
            &["pr", "create", "--body-file", "missing.md"][..],
            "cannot be read",
        ),
        (&["pr", "create", "-F", "empty.md"], "is empty"),
        (&["pr", "create", "--body-file", "folder"], "is a directory"),
    ] {
        let error = check(argv).unwrap_err().to_string();
        assert!(error.contains(problem), "{argv:?}: {error}");
        assert!(error.contains("nothing was journaled"), "{error}");
    }
}
