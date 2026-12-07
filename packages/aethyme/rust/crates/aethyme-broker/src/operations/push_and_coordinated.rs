use super::redaction::{add_failure_stderr, redacted_failure_stderr};
use super::*;

fn add_operation_liveness(details: &mut serde_json::Value, liveness: serde_json::Value) {
    if let Some(details) = details.as_object_mut() {
        details.insert("operation_liveness".into(), liveness);
    }
}

fn add_failure_stderr_if_complete(
    details: &mut serde_json::Value,
    stderr: &[u8],
    stderr_truncated: bool,
) {
    if !stderr_truncated {
        add_failure_stderr(details, stderr);
    }
}

fn with_push_planning(mut extra: serde_json::Value, planning: &PushPlanning) -> serde_json::Value {
    if let (Some(extra), Some(push)) = (extra.as_object_mut(), planning.journal_value()) {
        extra.insert("push_reconciliation".into(), push);
    }
    extra
}

/// Push sources that mean something different in each worktree.
///
/// Refs under `refs/` are shared by every worktree of a repository, so
/// `main:refs/heads/x` resolves identically wherever the command runs. `HEAD`
/// does not -- it is per-worktree state. `broker git` executes inside the
/// *session* worktree rather than the caller's, so a `HEAD:` refspec sent from
/// somewhere else silently publishes the session's commit under the caller's
/// chosen branch name, and the push reports success (#269).
pub(crate) fn worktree_relative_push_sources(args: &[String]) -> Vec<String> {
    let Some(args) = git_subcommand_args(args) else {
        return Vec::new();
    };
    if args.first().map(String::as_str) != Some("push") {
        return Vec::new();
    }
    args.iter()
        .skip(1)
        .filter(|argument| !argument.starts_with('-'))
        .filter(|argument| {
            let refspec = argument.strip_prefix('+').unwrap_or(argument);
            let source = refspec.split(':').next().unwrap_or(refspec);
            let base = source.split(['~', '^']).next().unwrap_or(source);
            base == "HEAD" || base == "@" || base.starts_with("@{")
        })
        .cloned()
        .collect()
}

/// Whether `candidate` is the session worktree or lives inside it.
///
/// Compared after canonicalization so a symlinked temporary directory -- the
/// normal shape of a scratch checkout on macOS -- is not mistaken for a
/// different tree.
pub(crate) fn is_within(candidate: &Path, root: &Path) -> bool {
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    canonical(candidate).starts_with(canonical(root))
}

/// Time one stage of a brokered `git push` as `name`, and nothing otherwise.
///
/// The coordinated lane also carries fetches and gh writes; only a push's
/// stages are named, so `push_git` in a push's telemetry splits into the
/// remote reads, the lock wait and the push process itself.
fn push_stage_span(push: bool, name: &'static str) -> Option<crate::phase_telemetry::Span> {
    push.then(|| crate::phase_telemetry::span(name))
}

/// A pushed destination ref, and a check of the tip a push's under-lock
/// remote read saw there (`None`: the ref does not exist on the remote).
pub(crate) type RemoteTipCheck<'a> = (&'a str, &'a dyn Fn(Option<&str>) -> Result<(), String>);

/// Native JJ only replaces the child process. The Git-shaped request still
/// declares the exact ref footprint for locking, policy and reconciliation.
enum JjTransport<'a> {
    FetchBranch(&'a str),
    BookmarkPush {
        operation: &'a str,
        bookmark: &'a str,
        head: &'a str,
        gated_base: &'a str,
    },
}

fn plan_exact_push(
    cwd: &Path,
    args: &[String],
    target: Option<&crate::ResolvedRemoteTarget>,
) -> PushPlanning {
    plan_exact_push_observing(cwd, args, target, None, &mut None)
}

/// [`plan_exact_push`], and when `observe_default` names a remote ref, read
/// it in the same `ls-remote` as the pre-push evidence into `observed`.
///
/// The plan -- and so the pre-push value unknown-outcome recovery relies on
/// -- is exactly what [`plan_exact_push`] returns: the extra ref is one more
/// pattern whose lines never enter the destinations' evidence. `observed`
/// stays `None` whenever the plan does not reach the remote read, the read
/// fails, or the remote's answer for the extra ref is ambiguous.
fn plan_exact_push_observing(
    cwd: &Path,
    args: &[String],
    target: Option<&crate::ResolvedRemoteTarget>,
    observe_default: Option<&str>,
    observed: &mut Option<RemoteDefaultObservation>,
) -> PushPlanning {
    let Some(args) = git_subcommand_args(args) else {
        return PushPlanning::NotApplicable;
    };
    if args.first().map(String::as_str) != Some("push") {
        return PushPlanning::NotApplicable;
    }
    let Some(target) = target else {
        return PushPlanning::Unsupported {
            reason: "push_target_is_not_a_resolved_remote",
        };
    };
    if args.iter().any(|argument| {
        matches!(
            argument.as_str(),
            "--all"
                | "--delete"
                | "--dry-run"
                | "--follow-tags"
                | "--mirror"
                | "--prune"
                | "--tags"
        )
    }) {
        return PushPlanning::Unsupported {
            reason: "push_uses_implicit_or_set_expanding_options",
        };
    }
    let remote_positions = args
        .iter()
        .enumerate()
        .skip(1)
        .filter_map(|(index, argument)| (argument == &target.remote_name).then_some(index))
        .collect::<Vec<_>>();
    let [remote_index] = remote_positions.as_slice() else {
        return PushPlanning::Unsupported {
            reason: "push_remote_position_is_not_unique",
        };
    };
    let refspecs = &args[*remote_index + 1..];
    if refspecs.is_empty()
        || refspecs
            .iter()
            .any(|refspec| refspec.starts_with('-') || refspec == "--")
    {
        return PushPlanning::Unsupported {
            reason: "push_does_not_have_only_explicit_refspecs",
        };
    }

    let Ok(repo) = crate::GitRepo::discover(cwd) else {
        return PushPlanning::Unavailable {
            reason: "local_repository_evidence_unavailable",
        };
    };
    let mut seen_destinations = BTreeSet::new();
    let mut destinations = Vec::with_capacity(refspecs.len());
    for refspec in refspecs {
        let refspec = refspec.strip_prefix('+').unwrap_or(refspec);
        // A refspec without a colon pushes the named ref to the ref of the
        // same name on the remote, so its destination is derivable locally.
        // Resolving it here is what lets a failed `push origin <branch>`,
        // `push -u origin HEAD`, or `push origin refs/tags/<tag>` be
        // classified from remote evidence instead of being reported as an
        // unknown outcome that write-blocks the repository.
        let resolved_destination;
        let (source, destination) = match refspec.split_once(':') {
            Some(pair) => pair,
            None => {
                let Some(full) = repo.full_ref_name(refspec) else {
                    return PushPlanning::Unsupported {
                        reason: "push_refspec_does_not_resolve_to_one_local_ref",
                    };
                };
                resolved_destination = full;
                (refspec, resolved_destination.as_str())
            }
        };
        if source.is_empty()
            || destination.is_empty()
            || source.starts_with('-')
            || source.contains(':')
            || destination.contains(':')
            || !destination.starts_with("refs/")
            || !seen_destinations.insert(destination.to_string())
            || repo.validate_push_destination(destination).is_err()
        {
            return PushPlanning::Unsupported {
                reason: "push_refspec_is_not_one_unique_full_destination",
            };
        }
        let Ok(proposed_sha) = repo.resolve_push_source(source) else {
            return PushPlanning::Unavailable {
                reason: "push_source_object_is_unavailable",
            };
        };
        if proposed_sha.len() != 40 || !proposed_sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return PushPlanning::Unavailable {
                reason: "push_source_object_is_not_a_full_sha",
            };
        }
        destinations.push(ExactPushDestination {
            destination_ref: destination.into(),
            pre_push_sha: None,
            proposed_sha: proposed_sha.to_ascii_lowercase(),
        });
    }

    let destination_refs = destinations
        .iter()
        .map(|destination| destination.destination_ref.clone())
        .collect::<Vec<_>>();
    let read_started_at_ms = crate::clock::epoch_ms();
    let read = match observe_default {
        Some(default_ref) => repo
            .remote_ref_oids_with_advisory(&target.remote_name, &destination_refs, default_ref)
            .map(|observation| (observation.refs, observation.advisory)),
        None => repo
            .remote_ref_oids(&target.remote_name, &destination_refs)
            .map(|refs| (refs, None)),
    };
    let Ok((pre_push, default_oid)) = read else {
        return PushPlanning::Unavailable {
            reason: "pre_push_remote_evidence_unavailable",
        };
    };
    *observed =
        observe_default
            .zip(default_oid)
            .map(|(remote_ref, oid)| RemoteDefaultObservation {
                remote_ref: remote_ref.to_string(),
                oid,
                read_started_at_ms,
            });
    for destination in &mut destinations {
        destination.pre_push_sha = pre_push
            .get(&destination.destination_ref)
            .cloned()
            .flatten();
    }
    PushPlanning::Planned(ExactPushPlan {
        remote: target.remote_name.clone(),
        destinations,
    })
}

// Freeze the source objects before hooks run. A session-local commit may move
// a named ref without taking the remote operation lane.
fn pin_push_sources(args: &[String], plan: &ExactPushPlan) -> Option<Vec<String>> {
    let command_index = git_subcommand_index(args)?;
    let subcommand = args.get(command_index..)?;
    if subcommand.first().map(String::as_str) != Some("push") {
        return None;
    }
    let remote_positions = subcommand
        .iter()
        .enumerate()
        .skip(1)
        .filter_map(|(index, arg)| (arg == &plan.remote).then_some(index))
        .collect::<Vec<_>>();
    let [remote_index] = remote_positions.as_slice() else {
        return None;
    };
    let first_refspec = command_index + *remote_index + 1;
    if plan.destinations.is_empty()
        || args.len().saturating_sub(first_refspec) != plan.destinations.len()
    {
        return None;
    }
    let mut pinned = args.to_vec();
    for (index, destination) in plan.destinations.iter().enumerate() {
        let force = args[first_refspec + index].starts_with('+');
        pinned[first_refspec + index] = format!(
            "{}{}:{}",
            if force { "+" } else { "" },
            destination.proposed_sha,
            destination.destination_ref,
        );
    }
    Some(pinned)
}

// Setting upstream relies on a named local source, so preserve Git's ordinary
// hook execution and ref semantics instead of rewriting that source to an OID.
fn push_sets_upstream(args: &[String]) -> bool {
    git_subcommand_args(args).is_some_and(|args| {
        args.iter().skip(1).any(|arg| {
            arg == "--set-upstream"
                || (arg.starts_with('-') && !arg.starts_with("--") && arg.contains('u'))
        })
    })
}

struct ExactPushObservation {
    classification: &'static str,
    outcome: Option<&'static str>,
    destinations: Vec<serde_json::Value>,
}

fn classify_exact_push_observation(
    plan: &ExactPushPlan,
    observed: &std::collections::BTreeMap<String, Option<String>>,
) -> ExactPushObservation {
    let mut all_pre_push = true;
    let mut all_proposed = true;
    let mut every_observation_is_expected = true;
    let destinations = plan
        .destinations
        .iter()
        .map(|destination| {
            let observed_sha = observed
                .get(&destination.destination_ref)
                .cloned()
                .flatten();
            all_pre_push &= observed_sha == destination.pre_push_sha;
            all_proposed &= observed_sha.as_deref() == Some(destination.proposed_sha.as_str());
            every_observation_is_expected &= observed_sha == destination.pre_push_sha
                || observed_sha.as_deref() == Some(destination.proposed_sha.as_str());
            json!({
                "destination_ref": destination.destination_ref,
                "pre_push_sha": destination.pre_push_sha,
                "proposed_sha": destination.proposed_sha,
                "observed_sha": observed_sha,
            })
        })
        .collect::<Vec<_>>();
    let (classification, outcome) = if all_proposed {
        ("succeeded", Some("succeeded"))
    } else if all_pre_push {
        ("failed", Some("failed"))
    } else if every_observation_is_expected {
        ("partial", None)
    } else {
        ("unknown", None)
    };
    ExactPushObservation {
        classification,
        outcome,
        destinations,
    }
}

fn reconcile_failed_push(
    cwd: &Path,
    planning: &PushPlanning,
    remote_contact: Option<RemoteContactEvidence>,
) -> Option<(OperationStatus, serde_json::Value)> {
    let PushPlanning::Planned(plan) = planning else {
        return planning.journal_value().map(|mut value| {
            value["evidence"] = json!({
                "classification": "unknown",
                "reason": "exact_push_plan_unavailable",
            });
            (OperationStatus::OutcomeUnknown, value)
        });
    };
    let Ok(repo) = crate::GitRepo::discover(cwd) else {
        let mut value = planning.journal_value().expect("planned push");
        value["evidence"] = json!({
            "classification": "unknown",
            "reason": "local_repository_evidence_unavailable",
        });
        return Some((OperationStatus::OutcomeUnknown, value));
    };
    let destination_refs = plan
        .destinations
        .iter()
        .map(|destination| destination.destination_ref.clone())
        .collect::<Vec<_>>();
    let Ok(observed) = repo.remote_ref_oids(&plan.remote, &destination_refs) else {
        let mut value = planning.journal_value().expect("planned push");
        value["evidence"] = json!({
            "classification": "unknown",
            "reason": "post_push_remote_evidence_unavailable",
        });
        return Some((OperationStatus::OutcomeUnknown, value));
    };

    let observation = classify_exact_push_observation(plan, &observed);
    let status = match observation.outcome {
        Some("succeeded") => OperationStatus::Succeeded,
        Some("failed") => OperationStatus::Failed,
        _ => OperationStatus::OutcomeUnknown,
    };
    let mut value = planning.journal_value().expect("planned push");
    value["evidence"] = json!({
        "classification": observation.classification,
        "destinations": observation.destinations,
    });
    if let Some(remote_contact) = remote_contact {
        value["evidence"]["remote_contact"] = json!(remote_contact.remote_contact);
        value["evidence"]["remote_write_contact"] = json!(remote_contact.remote_write_contact);
        value["evidence"]["remote_not_contacted"] = json!(remote_contact.remote_not_contacted);
    }
    Some((status, value))
}

/// How long a remote read that settles an unknown push may take. It runs
/// after a timeout or under another write's lanes, so it is short: a remote
/// too slow to answer leaves the outcome unknown, as before.
const UNKNOWN_PUSH_REMOTE_READ_BUDGET: Duration = Duration::from_secs(15);

/// The bound on the remote read that plans a push before its hook runs.
const PRE_LANE_REMOTE_READ_BUDGET: Duration = Duration::from_secs(60);

/// After a push whose transfer was cut off, read the destinations once,
/// through the verified push endpoint bound to the operation's recorded
/// `repository` (a remote whose push URL no longer resolves to it proves
/// nothing). Returns the observed outcome (`succeeded` when every destination
/// holds the proposed commit, `failed` when every one is still at its old
/// value, `None` otherwise or when the read fails) with the journal value.
///
/// Only `succeeded` is proof on its own: a late server-side update can only
/// set the same value. `failed` proves nothing alone (a cut-off transfer may
/// still land); the caller pairs it with trace evidence that nothing was sent.
fn observe_timed_out_push(
    repo: &crate::GitRepo,
    repository: &str,
    planning: &PushPlanning,
) -> Option<(Option<&'static str>, serde_json::Value)> {
    let PushPlanning::Planned(plan) = planning else {
        return None;
    };
    let _span = crate::phase_telemetry::span("push_timeout_remote_read");
    let destination_refs = plan
        .destinations
        .iter()
        .map(|destination| destination.destination_ref.clone())
        .collect::<Vec<_>>();
    let observed = crate::git::with_git_deadline(UNKNOWN_PUSH_REMOTE_READ_BUDGET, || {
        repo.checked_push_remote_ref_oids(&plan.remote, repository, &destination_refs)
    });
    let Ok(observed) = observed else {
        crate::phase_telemetry::add("push_timeout_remote_unverified", Duration::ZERO);
        return None;
    };
    let observation = classify_exact_push_observation(plan, &observed);
    let mut value = planning.journal_value().expect("planned push");
    value["evidence"] = json!({
        "classification": observation.classification,
        "source": "post_timeout_remote_read",
        "destinations": observation.destinations,
    });
    Some((observation.outcome, value))
}

/// The settled status of a push stopped at its deadline, from the verified
/// remote read and the trace: every destination at the proposed commit is
/// `succeeded`; every one still at its old value *and* a trace showing Git
/// was still inside its own `pre-push` hook is `failed` (nothing sent);
/// anything else stays `None` (unknown).
fn settle_timed_out_push(
    observed: Option<Option<&'static str>>,
    killed_in_hook: bool,
) -> Option<OperationStatus> {
    match observed {
        Some(Some("succeeded")) => Some(OperationStatus::Succeeded),
        Some(Some("failed")) if killed_in_hook => Some(OperationStatus::Failed),
        _ => None,
    }
}

/// The rescue ref an operation wrote when it is a session rescue push: a
/// push the broker proved confined to `refs/aethyme/rescue/<its session id>`
/// (recomputed from the record, never trusted from a declared scope). Only
/// that session's rescue writes the ref, so an ambiguous rescue leaves only
/// that ref in doubt.
fn own_rescue_ref(operation: &CoordinatedOperation) -> Option<String> {
    if operation.provider != OperationProvider::Git {
        return None;
    }
    let command: Vec<String> = serde_json::from_str(&operation.command_json).ok()?;
    git_scopes::recorded_rescue_ref(command.get(1..)?, &operation.scope, operation.session_id)
}

/// The branch an unknown-outcome operation wrote when that branch is its own
/// session's branch: the lane a session push or session commit holds.
/// `None` for every other scope, which keeps blocking as before.
fn own_session_branch_scope(
    broker: &mut Broker,
    operation: &CoordinatedOperation,
) -> Option<String> {
    let scope = stored_resource_scope(operation)?;
    let branch = scope.strip_prefix("git-ref/refs/heads/")?;
    // A shared branch (the default branch, the integration branch) is never
    // a session's own, whatever a session record says: its ambiguity always
    // blocks everything.
    if broker
        .shared_branches()
        .iter()
        .any(|shared| shared == branch)
    {
        return None;
    }
    let session = broker.store().session(operation.session_id).ok()?;
    (session.branch == branch).then_some(scope)
}

/// Whether `request` names `branch`: a GitHub command whose ref targets
/// include it (a merge of its pull request, a branch delete,
/// `update-branch`), or a Git command any of whose arguments mentions it or
/// that addresses refs wholesale (`--all`, `--mirror`, `--prune`, `--tags`
/// widen to every branch). Conservative: naming it keeps the block.
fn request_names_branch(
    provider: OperationProvider,
    args: &[String],
    gh_named: &[String],
    branch: &str,
) -> bool {
    match provider {
        OperationProvider::Github => gh_named.iter().any(|named| named == branch),
        OperationProvider::Git => args.iter().any(|arg| {
            arg.contains(branch)
                || matches!(arg.as_str(), "--all" | "--mirror" | "--prune" | "--tags")
        }),
    }
}

/// Whether `request` may write `rescue_ref`: it names it, or addresses refs
/// wholesale, which also covers a glob refspec (`refs/*`,
/// `refs/aethyme/*:refs/aethyme/*`) and the matching refspec `:`.
fn request_may_touch_rescue_ref(
    provider: OperationProvider,
    args: &[String],
    gh_named: &[String],
    rescue_ref: &str,
) -> bool {
    request_names_branch(provider, args, gh_named, rescue_ref)
        || (provider == OperationProvider::Git
            && args
                .iter()
                .any(|arg| arg.contains('*') || arg.trim_start_matches('+') == ":"))
}

/// Settle an unknown push of a session's own branch from the remote, without
/// an operator. Its one destination must be the session's branch, read through
/// the verified push endpoint of the recorded repository. At exactly the
/// proposed commit it succeeded; still at the plan's old value
/// [`UNKNOWN_PUSH_SETTLE_AGE_MS`] after it ended, with its recorded provider
/// process and group proven gone, it did not happen. Only the
/// session's own lanes write that branch, so the observation cannot be another
/// session's write. Anything else (a third value, a deleted branch, the old
/// value too soon, a remote that does not answer) leaves it unknown.
fn try_reconcile_session_push(
    broker: &mut Broker,
    operation: &CoordinatedOperation,
    deadline: AdmissionDeadline,
) -> Result<bool, BrokerOpError> {
    // A failure to settle someone else's row must not fail this writer: the
    // row simply stays unknown and blocks as it did.
    Ok(
        try_reconcile_session_push_inner(broker, operation, deadline).unwrap_or_else(|_| {
            crate::phase_telemetry::add("unknown_push_auto_reconcile_error", Duration::ZERO);
            false
        }),
    )
}

/// How long after an unknown push ended a remote still at the push's old
/// value counts as "it did not happen". A server applies the commands of a
/// fully received push within seconds; a transfer cut off this long ago that
/// has still not landed never will.
const UNKNOWN_PUSH_SETTLE_AGE_MS: i64 = 10 * 60 * 1000;

/// How an unknown push of a session's own branch settles, from the outcome
/// the remote read classified, how long ago the push ended and whether the
/// process that carried it out is proven gone. At the proposed commit it
/// succeeded. At the old value it did not happen only when it ended
/// [`UNKNOWN_PUSH_SETTLE_AGE_MS`] ago *and* its recorded provider and that
/// provider's process group are gone: a provider still alive (a push the
/// broker lost track of, or one a broker that died left orphaned with no
/// deadline) may still land it. Otherwise it stays unknown, and the error is
/// the counter that says why.
fn settle_unknown_session_push(
    outcome: Option<&str>,
    ended_ms_ago: i64,
    provider_gone: impl FnOnce() -> bool,
) -> Result<OperationStatus, &'static str> {
    match outcome {
        Some("succeeded") => Ok(OperationStatus::ReconciledSucceeded),
        Some("failed") if ended_ms_ago >= UNKNOWN_PUSH_SETTLE_AGE_MS => {
            if provider_gone() {
                Ok(OperationStatus::ReconciledFailed)
            } else {
                Err("unknown_push_auto_reconcile_provider_not_proven_gone")
            }
        }
        _ => Err("unknown_push_auto_reconcile_left_unknown"),
    }
}

/// Whether the provider process an operation recorded (`provider_process`)
/// and its process group are proven gone. An operation that recorded none,
/// or an identity that cannot be checked, proves nothing.
fn recorded_provider_gone(details: &serde_json::Value) -> bool {
    details
        .get("provider_process")
        .and_then(|value| {
            serde_json::from_value::<crate::file_lock::artifact_use::ProcessStartIdentity>(
                value.clone(),
            )
            .ok()
        })
        .is_some_and(|process| {
            crate::file_lock::artifact_use::process_and_group_proven_gone(&process)
        })
}

/// Whether an operation still marked `running` was left behind: its owner
/// (the broker process that carried it out) is proven gone, and so is the
/// provider process it recorded, when it recorded one. Proves nothing about
/// the operation's outcome: a remote write left this way stays `running`
/// for `operations reconcile`. An unreadable provider identity, or a pid
/// that still exists (including a reused one), is not proof.
pub(crate) fn running_operation_orphaned(operation: &CoordinatedOperation) -> bool {
    if operation.status != OperationStatus::Running || operation.finished_at.is_some() {
        return false;
    }
    operation_owner_proven_gone(operation)
}

/// Whether the broker process that owns `operation` (its recorded pid) is
/// proven gone, and so is the provider process it recorded, when it recorded
/// one. A pid that cannot be probed, or that still exists (including a reused
/// one), is not proof: the owner may be a live command waiting on a lock.
pub(crate) fn operation_owner_proven_gone(operation: &CoordinatedOperation) -> bool {
    if !process_is_gone(operation.pid) {
        return false;
    }
    let details = operation
        .details_json
        .as_deref()
        .and_then(|value| serde_json::from_str::<serde_json::Value>(value).ok())
        .unwrap_or_else(|| json!({}));
    details.get("provider_process").is_none() || recorded_provider_gone(&details)
}

fn try_reconcile_session_push_inner(
    broker: &mut Broker,
    operation: &CoordinatedOperation,
    deadline: AdmissionDeadline,
) -> Result<bool, BrokerOpError> {
    if operation.provider != OperationProvider::Git
        || operation.status != OperationStatus::OutcomeUnknown
        || operation.effect == OperationEffect::Read
    {
        return Ok(false);
    }
    // The destination the push wrote: its session's own branch, or its
    // session's own rescue ref.
    let branch_ref = match own_session_branch_scope(broker, operation) {
        Some(scope) => scope.trim_start_matches("git-ref/").to_string(),
        None => match own_rescue_ref(operation) {
            Some(rescue_ref) => rescue_ref,
            None => return Ok(false),
        },
    };
    let mut details = operation
        .details_json
        .as_deref()
        .and_then(|value| serde_json::from_str::<serde_json::Value>(value).ok())
        .unwrap_or_else(|| json!({}));
    let Some(plan) = details
        .get("push_reconciliation")
        .filter(|push| push["planning"].as_str() == Some("planned"))
        .and_then(|push| serde_json::from_value::<ExactPushPlan>(push["plan"].clone()).ok())
    else {
        return Ok(false);
    };
    let [destination] = plan.destinations.as_slice() else {
        return Ok(false);
    };
    if destination.destination_ref != branch_ref
        || destination.proposed_sha.len() != 40
        || !destination
            .proposed_sha
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Ok(false);
    }
    let _span = crate::phase_telemetry::span("unknown_push_auto_reconcile");
    // Prove the provider gone *before* the remote read: a provider still
    // alive during the read could land the push after it and then exit, so
    // an old value read before its exit proves nothing. Checked only when the
    // push is old enough for a `failed` settlement at all; `succeeded` needs
    // no provider proof, so the read still runs when this answers no.
    let ended_at = operation.finished_at.unwrap_or(operation.updated_at);
    let ended_ms_ago = unix_now_ms().saturating_sub(ended_at);
    let provider_gone =
        ended_ms_ago >= UNKNOWN_PUSH_SETTLE_AGE_MS && recorded_provider_gone(&details);
    let budget = deadline
        .remaining()
        .map_or(UNKNOWN_PUSH_REMOTE_READ_BUDGET, |left| {
            left.min(UNKNOWN_PUSH_REMOTE_READ_BUDGET)
        });
    let refs = vec![destination.destination_ref.clone()];
    let observed = crate::git::with_git_deadline(budget, || {
        broker.repo_handle().checked_push_remote_ref_oids(
            &plan.remote,
            &operation.repository,
            &refs,
        )
    });
    let Ok(observed) = observed else {
        crate::phase_telemetry::add("unknown_push_auto_reconcile_unavailable", Duration::ZERO);
        return Ok(false);
    };
    let observation = classify_exact_push_observation(&plan, &observed);
    // At the proposed commit: succeeded. At the old value long after the
    // push ended: it did not happen. A missing branch whose old value was a
    // commit, a third value, or the old value too soon after: unknown.
    let status =
        match settle_unknown_session_push(observation.outcome, ended_ms_ago, || provider_gone) {
            Ok(status) => status,
            Err(left_unknown) => {
                crate::phase_telemetry::add(left_unknown, Duration::ZERO);
                return Ok(false);
            }
        };
    let succeeded = status == OperationStatus::ReconciledSucceeded;
    if let Some(host_id) = &operation.host_operation_id {
        crate::host_operations::reconcile_host_operation_with_deadline(
            &broker.host_operation_database_path()?,
            host_id,
            succeeded,
            deadline.at,
        )?;
    }
    details["reconciliation"] = json!({
        "source": "session_push_remote_read",
        "outcome": status.as_str(),
        "remote": plan.remote,
        "destinations": observation.destinations,
        "observed_at": unix_now_ms(),
    });
    let settled = broker
        .store()
        .reconcile_observed_operation(operation, &details.to_string(), status, operation.exit_code)?
        .is_some();
    if settled {
        crate::phase_telemetry::add(
            if succeeded {
                "unknown_push_auto_reconcile_succeeded"
            } else {
                "unknown_push_auto_reconcile_failed"
            },
            Duration::ZERO,
        );
    }
    Ok(settled)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RemoteContactEvidence {
    remote_contact: &'static str,
    remote_write_contact: &'static str,
    remote_not_contacted: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct GitTransferTrace {
    pre_push_hook: bool,
    pre_push_hook_failed: bool,
    remote_transport: bool,
    /// When the top-level `git push` finished reading the remote's refs, in
    /// ms since that process started: the point where Git runs `pre-push`.
    /// Telemetry only.
    remote_refs_read_ms: Option<u64>,
    /// When the top-level `git push` started its pre-push hook, in ms since
    /// that process started. Telemetry only.
    pre_push_hook_started_ms: Option<u64>,
    /// How long that hook ran, in ms. Telemetry only.
    pre_push_hook_ms: Option<u64>,
    /// The top-level `git push` started a child Git itself classes as the
    /// `pre-push` hook (`child_class` `hook` with `hook_name` `pre-push`, or
    /// an `argv[0]` whose file name is `pre-push`), not merely a child whose
    /// command line mentions it (a remote URL can).
    top_level_pre_push_hook_child: bool,
    /// The top-level `git push` entered its `transport_push/get_refs_list`
    /// region: it began asking a remote for its refs.
    remote_refs_list_started: bool,
    /// The top-level `git push` left that region at least once: some remote
    /// answered with its refs, after which Git may send ref updates.
    remote_refs_list_finished: bool,
    /// The top-level `git push` entered `transport_push/push_refs`, the
    /// region that sends ref updates.
    push_refs_started: bool,
    /// The top-level process's own exit status, from its `exit` or `atexit`
    /// event. `None` when the trace does not show the process ending.
    exit_code: Option<i64>,
}

/// Trace2 seconds (`t_abs`, `t_rel`) as whole microseconds.
fn trace2_us(value: Option<&serde_json::Value>) -> Option<u64> {
    let seconds = value?.as_f64()?;
    (seconds.is_finite() && seconds >= 0.0).then(|| (seconds * 1_000_000.0).round() as u64)
}

const MICROS_PER_DAY: i64 = 86_400_000_000;

/// A Trace2 `time` field (`2026-11-12T21:33:06.477074Z`, always UTC) as
/// microseconds since that day's midnight. Differences between two of these
/// are taken modulo one day, which is exact for any push shorter than a day.
fn trace2_time_of_day_us(value: Option<&serde_json::Value>) -> Option<i64> {
    let clock = value?.as_str()?.split_once('T')?.1.strip_suffix('Z')?;
    let (hms, fraction) = clock.split_once('.').unwrap_or((clock, ""));
    let mut parts = hms.split(':').map(|part| part.parse::<i64>().ok());
    let (hours, minutes, seconds) = (parts.next()??, parts.next()??, parts.next()??);
    if parts.next().is_some() || fraction.len() > 9 || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let micros = format!("{fraction:0<6}")[..6].parse::<i64>().ok()?;
    Some(((hours * 60 + minutes) * 60 + seconds) * 1_000_000 + micros)
}

/// Split a push process's wall time at its pre-push hook: before it (Git
/// connecting and reading the remote's refs), the hook itself, and after it
/// (sending the pack and the remote updating the ref). A push that ran no
/// hook (none installed, or hooks ran outside the lock) splits at the end of
/// the ref read with a zero hook. `None` when the trace shows neither point.
fn push_process_split(
    trace: &GitTransferTrace,
    process: std::time::Duration,
) -> Option<[(&'static str, std::time::Duration); 3]> {
    let (before, hook) = match trace.pre_push_hook_started_ms {
        Some(started) => (started, trace.pre_push_hook_ms?),
        None if !trace.pre_push_hook => (trace.remote_refs_read_ms?, 0),
        None => return None,
    };
    let before = std::time::Duration::from_millis(before);
    let hook = std::time::Duration::from_millis(hook);
    Some([
        ("push_git_process_before_hook", before),
        ("push_git_process_hook", hook),
        (
            "push_git_process_after_hook",
            process.saturating_sub(before).saturating_sub(hook),
        ),
    ])
}

/// Attribute the stopped process without treating an incomplete trace as proof
/// that a remote write did or did not happen.
fn push_timeout_timing(trace: &GitTransferTrace, elapsed: Duration) -> serde_json::Value {
    let stage = if trace.push_refs_started {
        "transfer"
    } else if trace.pre_push_hook_started_ms.is_some() && trace.pre_push_hook_ms.is_none() {
        "pre_push_hook"
    } else if trace.remote_refs_list_started && !trace.remote_refs_list_finished {
        "remote_ref_listing"
    } else {
        "unknown"
    };
    let before = trace
        .pre_push_hook_started_ms
        .or(trace.remote_refs_read_ms)
        .map(Duration::from_millis)
        .filter(|before| *before <= elapsed);
    let mut timing = json!({ "stage": stage, "process_ms": elapsed.as_millis() });
    if let Some(before) = before {
        timing["before_hook_ms"] = json!(before.as_millis());
        if stage == "pre_push_hook" {
            timing["hook_elapsed_ms"] = json!((elapsed - before).as_millis());
        }
    }
    if let Some([_, (_, hook), (_, after)]) = push_process_split(trace, elapsed) {
        timing["hook_ms"] = json!(hook.as_millis());
        if stage == "transfer" {
            timing["after_hook_ms"] = json!(after.as_millis());
        }
    }
    timing
}

impl GitTransferTrace {
    /// Whether a push stopped at its deadline was still inside its own
    /// `pre-push` hook: the hook started, never ended, and Git never entered
    /// `push_refs`, the one region that sends ref updates (it runs only after
    /// the hook exits zero). Nothing that can change a remote ref was sent,
    /// so the timeout is a plain failure, not an unknown outcome.
    ///
    /// Trace events alone cannot prove absence: Git stops writing Trace2 on a
    /// write error and keeps pushing. So this also requires a live trace with
    /// regions (the ref listing finished) and a child Git itself classes as
    /// the hook, and the caller acts on it only when a verified remote read
    /// also finds every destination still at its old value.
    fn killed_in_pre_push_hook(&self) -> bool {
        !self.push_refs_started
            && self.remote_refs_list_finished
            && self.top_level_pre_push_hook_child
            && self.pre_push_hook_started_ms.is_some()
            && self.pre_push_hook_ms.is_none()
    }

    /// Whether the push provably ended before it could send any ref update.
    ///
    /// `git push` asks each remote URL for its refs inside
    /// `transport_push/get_refs_list` and only after leaving that region runs
    /// `pre-push` and enters `push_refs`, the one place ref updates are sent.
    /// A top-level process that entered the listing, never left it, never
    /// reached `push_refs` or a hook, and then exited non-zero died while
    /// connecting or reading the ref advertisement: DNS failure, refused or
    /// unreachable connection, TLS or SSH handshake failure, authentication,
    /// or a reset during the advertisement. Nothing that can change a remote
    /// ref was ever sent. This rests on Git's own region structure, not on its
    /// (localisable) messages. Anything less complete -- no trace, no exit
    /// event, a listing that finished for any URL -- proves nothing.
    fn ended_before_remote_refs_listed(&self) -> bool {
        self.remote_refs_list_started
            && !self.remote_refs_list_finished
            && !self.push_refs_started
            && !self.pre_push_hook
            && self.exit_code.is_some_and(|code| code != 0)
    }

    fn remote_contact(self) -> Option<RemoteContactEvidence> {
        if self.pre_push_hook_failed {
            Some(RemoteContactEvidence {
                remote_contact: if self.remote_transport {
                    "contacted"
                } else {
                    "not_contacted"
                },
                remote_write_contact: "not_contacted",
                remote_not_contacted: !self.remote_transport,
            })
        } else if self.remote_transport {
            Some(RemoteContactEvidence {
                remote_contact: "contacted",
                remote_write_contact: "unknown",
                remote_not_contacted: false,
            })
        } else {
            None
        }
    }
}

fn inspect_git_transfer_trace(path: &Path) -> GitTransferTrace {
    let Ok(contents) = std::fs::read_to_string(path) else {
        return GitTransferTrace::default();
    };
    parse_git_transfer_trace(&contents)
}

fn parse_git_transfer_trace(contents: &str) -> GitTransferTrace {
    // Child ids are numbered per process, so a nested Git command's child 1
    // is not the top-level push's child 1: key them by session id too.
    let mut pre_push_children = BTreeSet::new();
    let mut trace = GitTransferTrace::default();
    // The top-level process's start, as (wall clock of day, `t_abs`) in us.
    // Trace2 puts no process-relative clock on `child_start` or
    // `region_leave`, only the wall-clock `time`, so offsets are measured
    // from the `start` event, which carries both.
    let mut process_start: Option<(i64, u64)> = None;
    let since_start_ms = |event: &serde_json::Value, start: Option<(i64, u64)>| {
        let (start_time, start_abs) = start?;
        let at = trace2_time_of_day_us(event.get("time"))?;
        let elapsed = u64::try_from((at - start_time).rem_euclid(MICROS_PER_DAY)).ok()?;
        Some((elapsed.saturating_add(start_abs) + 500) / 1000)
    };
    for line in contents.lines() {
        let Ok(event) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        // A hook's own Git commands inherit GIT_TRACE2_EVENT and append to the
        // same file with a nested `parent/child` session id; their clocks
        // start at their own launch, so only top-level events are timed.
        let sid = event.get("sid").and_then(serde_json::Value::as_str);
        let top_level = sid.is_none_or(|sid| !sid.contains('/'));
        let kind = event.get("event").and_then(serde_json::Value::as_str);
        if top_level {
            let transport_push_region = |label: &str| {
                event.get("category").and_then(serde_json::Value::as_str) == Some("transport_push")
                    && event.get("label").and_then(serde_json::Value::as_str) == Some(label)
            };
            match kind {
                Some("region_enter") if transport_push_region("get_refs_list") => {
                    trace.remote_refs_list_started = true;
                }
                Some("region_leave") if transport_push_region("get_refs_list") => {
                    trace.remote_refs_list_finished = true;
                }
                Some("region_enter") if transport_push_region("push_refs") => {
                    trace.push_refs_started = true;
                }
                Some("exit" | "atexit") if trace.exit_code.is_none() => {
                    trace.exit_code = event.get("code").and_then(serde_json::Value::as_i64);
                }
                _ => {}
            }
        }
        match kind {
            Some("start") if top_level && process_start.is_none() => {
                process_start =
                    trace2_time_of_day_us(event.get("time")).zip(trace2_us(event.get("t_abs")));
            }
            Some("region_leave")
                if top_level
                    && trace.remote_refs_read_ms.is_none()
                    && event.get("label").and_then(serde_json::Value::as_str)
                        == Some("get_refs_list") =>
            {
                trace.remote_refs_read_ms = since_start_ms(&event, process_start);
            }
            Some("child_start") => {
                let Some(arguments) = event
                    .get("argv")
                    .or_else(|| event.get("child").and_then(|child| child.get("argv")))
                else {
                    continue;
                };
                let Some(arguments) = arguments.as_array() else {
                    continue;
                };
                let command = arguments
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_ascii_lowercase();
                let is_hook_child = (event.get("child_class").and_then(serde_json::Value::as_str)
                    == Some("hook")
                    && event.get("hook_name").and_then(serde_json::Value::as_str)
                        == Some("pre-push"))
                    || arguments
                        .first()
                        .and_then(serde_json::Value::as_str)
                        .and_then(|program| Path::new(program).file_name())
                        .is_some_and(|name| name == "pre-push");
                if top_level && is_hook_child {
                    trace.top_level_pre_push_hook_child = true;
                }
                if command.contains("pre-push") {
                    trace.pre_push_hook = true;
                    if let Some(child_id) =
                        event.get("child_id").and_then(serde_json::Value::as_u64)
                    {
                        pre_push_children.insert((sid.map(str::to_owned), child_id));
                    }
                    if top_level && trace.pre_push_hook_started_ms.is_none() {
                        trace.pre_push_hook_started_ms = since_start_ms(&event, process_start);
                    }
                }
                trace.remote_transport |= ["receive-pack", "upload-pack", "git-remote-", "ssh"]
                    .iter()
                    .any(|marker| command.contains(marker));
            }
            Some("child_exit")
                if event
                    .get("child_id")
                    .and_then(serde_json::Value::as_u64)
                    .is_some_and(|child_id| {
                        pre_push_children.contains(&(sid.map(str::to_owned), child_id))
                    }) =>
            {
                if event
                    .get("code")
                    .and_then(serde_json::Value::as_i64)
                    .is_some_and(|code| code != 0)
                {
                    trace.pre_push_hook_failed = true;
                }
                if top_level && trace.pre_push_hook_ms.is_none() {
                    trace.pre_push_hook_ms =
                        trace2_us(event.get("t_rel")).map(|micros| (micros + 500) / 1000);
                }
            }
            _ => {}
        }
    }
    trace
}

/// The `(command, action)` pair a `gh` invocation names.
///
/// Flags may precede the subcommand (`--repo o/n issue create`), and dropping
/// every `-` token would leave a flag's *value* looking positional. So match an
/// adjacent pair neither of whose halves is a flag, and require that the first
/// half is not itself the value of a preceding flag -- the same rule
/// [`crate::creates_pull_request`] applies to one hard-coded pair, generalised.
fn gh_subcommand(args: &[String]) -> Option<(&str, &str)> {
    let (_, command, action) = gh_subcommand_with_index(args)?;
    Some((command, action))
}

fn gh_subcommand_with_index(args: &[String]) -> Option<(usize, &str, &str)> {
    args.windows(2).enumerate().find_map(|(index, pair)| {
        (!pair[0].starts_with('-')
            && !pair[1].starts_with('-')
            && (index == 0 || !args[index - 1].starts_with('-')))
        .then(|| (index, pair[0].as_str(), pair[1].as_str()))
    })
}

/// Whether a coordinated GitHub command can change cached open-PR membership
/// or the head/base identity stored with that listing. Content-only edits do
/// not invalidate it, and option values are consumed before flags are checked.
/// Arbitrary `gh api` payloads and writes outside this broker retain the cache TTL.
fn gh_pr_topology_write(args: &[String]) -> bool {
    match gh_subcommand(args) {
        Some(("pr", "create" | "close" | "reopen" | "merge" | "update-branch")) => true,
        Some(("pr", "edit")) => gh_pr_edit_changes_base(args),
        _ => false,
    }
}

/// `gh pr edit` only affects the listing's topology when it changes the base.
/// Do not inspect body/title values: they are arbitrary content and can contain
/// flag-looking text. These are the value-taking edit options supported by
/// `gh`; their values must be skipped while scanning for `--base`.
pub(super) fn gh_pr_edit_changes_base(args: &[String]) -> bool {
    const VALUE_FLAGS: &[&str] = &[
        "-R",
        "--repo",
        "-t",
        "--title",
        "-b",
        "--body",
        "-F",
        "--body-file",
        "--attach",
        "-m",
        "--milestone",
        "--add-assignee",
        "--add-label",
        "--add-project",
        "--add-reviewer",
        "--remove-assignee",
        "--remove-label",
        "--remove-project",
        "--remove-reviewer",
    ];
    let Some((command_index, "pr", "edit")) = gh_subcommand_with_index(args) else {
        return false;
    };
    let mut index = command_index + 2;
    while let Some(argument) = args.get(index) {
        if argument == "--" {
            break;
        }
        if matches!(argument.as_str(), "-B" | "--base") {
            return args.get(index + 1).is_some();
        }
        if argument.starts_with("--base=") || argument.starts_with("-B") {
            return true;
        }
        if VALUE_FLAGS.contains(&argument.as_str()) {
            index += 2;
        } else {
            index += 1;
        }
    }
    false
}

fn should_invalidate_open_pr_listing(
    provider: OperationProvider,
    args: &[String],
    status: OperationStatus,
) -> bool {
    provider == OperationProvider::Github
        && matches!(
            status,
            OperationStatus::Succeeded | OperationStatus::OutcomeUnknown
        )
        && gh_pr_topology_write(args)
}

/// Every value a repeatable `gh` flag carries, in either spelling.
///
/// A spelling this does not recognise -- `pflag` also accepts the attached
/// shorthand `-lbug` -- yields no value, and every caller is written so that no
/// value means "behave as if this check did not exist". Missing a label is
/// then the status quo `gh` already reports; inventing one would refuse a
/// command that was going to work.
fn gh_flag_values<'a>(args: &'a [String], long: &str, short: Option<&str>) -> Vec<&'a str> {
    let long_assigned = format!("{long}=");
    let short_assigned = short.map(|short| format!("{short}="));
    let mut values = Vec::new();
    let mut pending = false;
    for arg in args {
        if pending {
            values.push(arg.as_str());
            pending = false;
        } else if arg == long || short.is_some_and(|short| arg == short) {
            pending = true;
        } else if let Some(value) = arg.strip_prefix(&long_assigned) {
            values.push(value);
        } else if let Some(value) = short_assigned
            .as_deref()
            .and_then(|prefix| arg.strip_prefix(prefix))
        {
            values.push(value);
        }
    }
    values
}

/// `gh` flags whose value must already name a label in the repository.
const GH_LABEL_FLAGS: &[(&str, Option<&str>)] = &[
    ("--label", Some("-l")),
    ("--add-label", None),
    ("--remove-label", None),
];

/// How many label names a refusal spells out before summarising the rest.
const LABEL_VOCABULARY_PREVIEW: usize = 40;

/// The labels a `gh` write asks GitHub to resolve by name.
///
/// `gh` resolves these against the repository *before* it creates anything and
/// refuses the whole command when one is unknown, so the vocabulary is a
/// precondition of the write rather than a part of it that could half-apply
/// (#184). Reads are excluded by the caller for a different reason: `--label`
/// on `issue list` is a filter, where an unknown name returns nothing instead
/// of failing.
///
/// One flag may carry several names -- `gh` parses these as comma-separated
/// lists -- and may be repeated.
fn gh_requested_labels(args: &[String]) -> Vec<String> {
    if !matches!(
        gh_subcommand(args),
        Some(("issue" | "pr", "create" | "edit"))
    ) {
        return Vec::new();
    }
    let mut labels: Vec<String> = Vec::new();
    for (long, short) in GH_LABEL_FLAGS {
        for value in gh_flag_values(args, long, *short) {
            for name in value.split(',') {
                let name = name.trim();
                if !name.is_empty() && !labels.iter().any(|seen| seen == name) {
                    labels.push(name.to_string());
                }
            }
        }
    }
    labels
}

/// The repository's label vocabulary, or `None` when it cannot be read.
///
/// Unreadable is not empty, and neither is a refusal. A machine that is
/// offline, unauthenticated or rate-limited may still be one where the write
/// itself would work, and turning that into "unknown label" would refuse valid
/// commands for a reason that has nothing to do with labels. The caller
/// degrades to the behaviour that existed before this check -- `gh` reports the
/// unknown name itself -- and the reconciliation below then says whether
/// anything was created.
fn github_label_vocabulary(repository: &str, cwd: &Path) -> Option<Vec<String>> {
    let output = provider_command(OperationProvider::Github)
        .args([
            "label", "list", "--repo", repository, "--limit", "500", "--json", "name",
        ])
        .current_dir(cwd)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    Some(
        parsed
            .as_array()?
            .iter()
            .filter_map(|label| label["name"].as_str().map(str::to_string))
            .collect(),
    )
}

/// Refuse a labelled write naming a label the repository does not define.
///
/// Refusing is the whole point: the caller runs this before anything is
/// journaled, queued or sent, so "was the issue created?" has exactly one
/// answer -- which the message states outright rather than leaving to be
/// inferred (#184).
fn refuse_undefined_labels(
    args: &[String],
    repository: &str,
    cwd: &Path,
) -> Result<(), BrokerOpError> {
    let requested = gh_requested_labels(args);
    if requested.is_empty() {
        return Ok(());
    }
    let Some(vocabulary) = github_label_vocabulary(repository, cwd) else {
        return Ok(());
    };
    // GitHub matches label names without regard to case, so refusing on case
    // alone would reject a name the command was going to apply.
    let unknown = requested
        .iter()
        .filter(|name| {
            !vocabulary
                .iter()
                .any(|known| known.eq_ignore_ascii_case(name))
        })
        .map(|name| format!("{name:?}"))
        .collect::<Vec<_>>();
    if unknown.is_empty() {
        return Ok(());
    }
    let noun = if unknown.len() == 1 {
        "label"
    } else {
        "labels"
    };
    let unknown = unknown.join(", ");
    let mut defined = vocabulary;
    defined.sort();
    let remainder = defined.len().saturating_sub(LABEL_VOCABULARY_PREVIEW);
    let defined = if defined.is_empty() {
        "it defines none".to_string()
    } else {
        let listed = defined
            .iter()
            .take(LABEL_VOCABULARY_PREVIEW)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        match remainder {
            0 => listed,
            more => format!("{listed}, and {more} more"),
        }
    };
    Err(BrokerOpError::InvalidCoordinatedOperation {
        reason: format!(
            "{repository} does not define the {noun} {unknown}, and `gh` resolves labels before it \
             creates anything -- so nothing was sent and nothing was created. Labels defined \
             there: {defined}"
        ),
    })
}

/// How many entries a post-failure listing reads back.
const CREATE_OBSERVATION_LIMIT: usize = 50;

/// A `gh` command that would have GitHub assign a new number.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CreatePlanning {
    NotApplicable,
    Unplannable { reason: &'static str },
    Planned(CreatePlan),
}

/// What makes a created resource findable after a run that exited non-zero.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
struct CreatePlan {
    /// The `gh` subcommand, which is also the collection to list.
    collection: String,
    /// The listing field whose value names this particular create.
    identity_field: String,
    identity: String,
    /// The highest number the repository had already assigned.
    ///
    /// A create that lands takes a number strictly greater than every number
    /// the repository had, so this one integer separates the resource this run
    /// created from one that merely looks like it. `None` means the
    /// observation failed, which is what keeps such an outcome unknown.
    watermark: Option<i64>,
}

impl CreatePlanning {
    fn journal_value(&self) -> Option<serde_json::Value> {
        match self {
            Self::NotApplicable => None,
            Self::Unplannable { reason } => Some(json!({
                "planning": "unplannable",
                "reason": reason,
            })),
            Self::Planned(plan) => Some(json!({
                "planning": "planned",
                "plan": plan,
            })),
        }
    }
}

/// Plan how a failed `gh issue create` / `gh pr create` would be recognised.
///
/// Identity is the title for an issue and the head branch for a pull request.
/// Neither is unique on its own, which is why the number watermark taken in
/// [`observe_create_watermark`] is what makes the pair conclusive.
///
/// Reading the checkout's branch is not a guess: it is the same thing `gh pr
/// create` does with an omitted `--head`. A detached HEAD has no branch to
/// read, and says so rather than proposing the literal `HEAD`.
fn plan_github_create(args: &[String], cwd: &Path) -> CreatePlanning {
    match gh_subcommand(args) {
        Some(("issue", "create")) => match gh_flag_values(args, "--title", Some("-t")).first() {
            Some(title) => CreatePlanning::Planned(CreatePlan {
                collection: "issue".into(),
                identity_field: "title".into(),
                identity: (*title).to_string(),
                watermark: None,
            }),
            None => CreatePlanning::Unplannable {
                reason: "issue_create_without_an_explicit_title",
            },
        },
        Some(("pr", "create")) => {
            let head = gh_flag_values(args, "--head", Some("-H"))
                .first()
                .map(|head| (*head).to_string())
                .or_else(|| {
                    crate::GitRepo::discover(cwd)
                        .ok()?
                        .current_branch()
                        .ok()
                        .filter(|branch| branch != "HEAD")
                });
            match head {
                Some(head) => CreatePlanning::Planned(CreatePlan {
                    collection: "pr".into(),
                    identity_field: "headRefName".into(),
                    identity: head,
                    watermark: None,
                }),
                None => CreatePlanning::Unplannable {
                    reason: "pull_request_create_without_a_resolvable_head",
                },
            }
        }
        _ => CreatePlanning::NotApplicable,
    }
}

/// One page of `gh <collection> list`, newest first.
fn github_list_within(
    collection: &str,
    repository: &str,
    fields: &[&str],
    limit: usize,
    cwd: &Path,
    deadline: AdmissionDeadline,
    stage: &str,
) -> Result<Option<Vec<serde_json::Value>>, BrokerOpError> {
    let limit = limit.to_string();
    let fields = fields.join(",");
    let mut command = provider_command(OperationProvider::Github);
    command
        .args([
            collection, "list", "--repo", repository, "--state", "all", "--limit", &limit,
            "--json", &fields,
        ])
        .current_dir(cwd);
    let output = output_within(command, deadline, repository, stage, None)?;
    if !output.status.success() {
        return Ok(None);
    }
    Ok(parse_github_listing(
        &output.stdout,
        output.stdout_truncated,
    ))
}

fn parse_github_listing(stdout: &[u8], stdout_truncated: bool) -> Option<Vec<serde_json::Value>> {
    if stdout_truncated {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_slice(stdout).ok()?;
    parsed.as_array().cloned()
}

/// Record the number the repository stands at before a create runs.
///
/// Costs one listing, and only for a create whose result could be recognised
/// at all. Taking it afterwards would be worthless: the whole question is
/// which numbers are new.
fn observe_create_watermark(
    planning: &mut CreatePlanning,
    repository: &str,
    cwd: &Path,
    deadline: AdmissionDeadline,
) -> Result<(), BrokerOpError> {
    let CreatePlanning::Planned(plan) = planning else {
        return Ok(());
    };
    plan.watermark = github_list_within(
        &plan.collection,
        repository,
        &["number"],
        1,
        cwd,
        deadline,
        "observing GitHub create watermark",
    )?
    .map(|listed| {
        // A repository with nothing in the collection yet has no number, and 0
        // is below every number GitHub assigns.
        listed
            .first()
            .and_then(|entry| entry["number"].as_i64())
            .unwrap_or(0)
    });
    Ok(())
}

/// The URL `gh` prints for a resource it just created in this repository.
///
/// Scoped to the asserted repository, so an unrelated link in the output -- one
/// quoted by an error message, one in a template -- cannot be read as proof
/// that something was created.
fn created_resource_url(stdout: &str, repository: &str) -> Option<String> {
    let mut segments = repository.rsplit('/');
    let name = segments.next()?;
    let owner = segments.next()?;
    let needle = format!("/{owner}/{name}/").to_ascii_lowercase();
    stdout
        .split_whitespace()
        .find(|token| {
            let token = token.to_ascii_lowercase();
            token.starts_with("https://")
                && token.contains(&needle)
                && ["/issues/", "/pull/"].iter().any(|collection| {
                    token.rsplit_once(collection).is_some_and(|(_, number)| {
                        !number.is_empty() && number.chars().all(|digit| digit.is_ascii_digit())
                    })
                })
        })
        .map(str::to_string)
}

fn created_resource_url_if_complete(
    stdout: &str,
    repository: &str,
    stdout_truncated: bool,
) -> Option<String> {
    (!stdout_truncated)
        .then(|| created_resource_url(stdout, repository))
        .flatten()
}

/// HTTP statuses with which GitHub rejects a request outright: the request was
/// refused as invalid, unauthorized, conflicting or aimed at nothing, so it was
/// not applied. 408 and 429 are absent on purpose (the request may be retried
/// or may not have been read), as is every 5xx, which says nothing about
/// whether the write landed.
const GITHUB_REJECTION_STATUSES: &[u16] = &[400, 401, 403, 404, 409, 410, 422];

/// Refusal messages `gh` prints when GitHub declines the command's one
/// mutation, or when `gh` itself declines before sending it. Each is tied to
/// the commands whose first and only mutation it can describe.
const GITHUB_REFUSAL_MESSAGES: &[(&str, &str, &str)] = &[
    (
        "pr",
        "update-branch",
        "Cannot update PR branch due to conflicts",
    ),
    ("pr", "merge", "is not mergeable"),
];

/// The GraphQL mutations each single-mutation command sends. `gh` reports a
/// resolver's refusal as `GraphQL: <message> (<mutation>)`; an error naming
/// the command's own mutation is GitHub declining that mutation, so nothing
/// was applied (#549: `Auto merge is not allowed for this repository
/// (enablePullRequestAutoMerge)` write-blocked the repository as unknown).
const GITHUB_GRAPHQL_MUTATIONS: &[(&str, &str, &[&str])] = &[
    (
        "pr",
        "merge",
        &[
            "mergePullRequest",
            "enablePullRequestAutoMerge",
            "disablePullRequestAutoMerge",
            "enqueuePullRequest",
        ],
    ),
    ("pr", "update-branch", &["updatePullRequestBranch"]),
];

/// GraphQL error text that says the server failed rather than refused: the
/// mutation may still have run, so it never counts as a refusal.
const GITHUB_GRAPHQL_AMBIGUOUS: &[&str] = &["Something went wrong", "timeout", "timed out"];

/// The refused mutation and `gh`'s line for it, when stderr carries a GraphQL
/// error naming one of `command action`'s own mutations.
fn github_graphql_refusal<'a>(
    command: &str,
    action: Option<&str>,
    stderr: &'a str,
) -> Option<(&'static str, &'a str)> {
    let (_, _, mutations) =
        GITHUB_GRAPHQL_MUTATIONS
            .iter()
            .find(|(refused_command, refused_action, _)| {
                command == *refused_command && action == Some(*refused_action)
            })?;
    stderr.lines().find_map(|line| {
        let line = line.trim();
        let message = line.split_once("GraphQL: ")?.1;
        if GITHUB_GRAPHQL_AMBIGUOUS.iter().any(|ambiguous| {
            message
                .to_ascii_lowercase()
                .contains(&ambiguous.to_ascii_lowercase())
        }) {
            return None;
        }
        mutations
            .iter()
            .find(|mutation| message.contains(&format!("({mutation})")))
            .map(|mutation| (*mutation, line))
    })
}

/// Every `HTTP <status>` token `gh` printed, in its two spellings:
/// `HTTP 422: Validation Failed (...)` and `gh: Not Found (HTTP 404)`.
fn github_http_statuses(stderr: &str) -> Vec<u16> {
    stderr
        .match_indices("HTTP ")
        .filter_map(|(index, _)| {
            let rest = &stderr[index + "HTTP ".len()..];
            let digits = rest.get(..3)?;
            let terminator = rest[3..].chars().next()?;
            (digits.bytes().all(|byte| byte.is_ascii_digit()) && matches!(terminator, ':' | ')'))
                .then(|| digits.parse().ok())
                .flatten()
        })
        .collect()
}

/// Evidence that GitHub definitively refused a coordinated write, so that it
/// had no effect and is safely `failed` rather than `outcome_unknown`.
///
/// Deliberately narrow. A failed write stays unknown unless all of these hold:
/// `gh` exited on its own with its generic error status (not a signal, a
/// crash, or a timeout, which the caller handles before this); the command is
/// one whose refusal can only describe its single mutation, so nothing was
/// applied before the refusal; and stderr carries an explicit server-side or
/// pre-flight rejection. A transport error, a 5xx, or any message not listed
/// here keeps the operation unknown, because a wrong "failed" is what makes a
/// blind retry look safe.
fn classify_github_refusal(
    args: &[String],
    exit_code: Option<i32>,
    stderr: &[u8],
) -> Option<serde_json::Value> {
    if exit_code != Some(1) {
        return None;
    }
    let stderr = String::from_utf8_lossy(stderr);
    let statuses = github_http_statuses(&stderr);
    if statuses.iter().any(|status| *status >= 500) {
        return None;
    }
    let command = args.first()?.as_str();
    let action = args.get(1).map(String::as_str);
    // `gh api` sends exactly one request unless it paginates; the other
    // commands here send one mutation.
    let single_request = match (command, action) {
        ("api", _) => !has_any(args, &["--paginate"]),
        ("pr", Some("update-branch" | "merge")) => true,
        _ => false,
    };
    if !single_request {
        return None;
    }
    if let Some(status) = statuses
        .iter()
        .find(|status| GITHUB_REJECTION_STATUSES.contains(status))
    {
        return Some(json!({
            "failure_class": "github_refused",
            "remote_outcome": "rejected",
            "evidence": { "http_status": status },
        }));
    }
    if let Some((mutation, line)) = github_graphql_refusal(command, action, &stderr) {
        return Some(json!({
            "failure_class": "github_refused",
            "remote_outcome": "rejected",
            "evidence": { "graphql_mutation": mutation, "message": line },
        }));
    }
    GITHUB_REFUSAL_MESSAGES
        .iter()
        .find(|(refused_command, refused_action, message)| {
            command == *refused_command
                && action == Some(*refused_action)
                && stderr.contains(message)
        })
        .map(|(_, _, message)| {
            json!({
                "failure_class": "github_refused",
                "remote_outcome": "rejected",
                "evidence": { "message": message },
            })
        })
}

/// `failure_class` of a push whose Git trace proves no ref update was sent.
const PUSH_FAILED_BEFORE_REMOTE_REFS: &str = "push_failed_before_remote_refs_listed";
/// `failure_class` of a `gh` write whose own output proves it sent nothing.
const GITHUB_REQUEST_NOT_SENT: &str = "github_request_not_sent";

/// Journal fields for a push that [`GitTransferTrace::ended_before_remote_refs_listed`].
fn push_failed_before_remote_refs(planning: &PushPlanning) -> serde_json::Value {
    let mut push = planning.journal_value().unwrap_or_else(|| json!({}));
    push["evidence"] = json!({
        "classification": "failed",
        "source": "git_trace2",
        "reason": "push_ended_before_remote_refs_listed",
        "remote_write_contact": "not_contacted",
    });
    json!({
        "failure_class": PUSH_FAILED_BEFORE_REMOTE_REFS,
        "remote_outcome": "not_sent",
        "remote_write_contact": "not_contacted",
        "recovery": "retry",
        "push_reconciliation": push,
    })
}

/// First lines `gh` prints when its flag and argument parser rejects the
/// command line. pflag and cobra produce these, in English and unlocalised,
/// while parsing -- before gh's own code runs, so before any request.
const GH_ARGUMENT_PARSE_ERRORS: &[&str] = &[
    "unknown flag: ",
    "unknown shorthand flag: ",
    "flag needs an argument: ",
    "bad flag syntax: ",
    "invalid argument \"",
    "required flag(s) ",
    "accepts ",
    "requires at least ",
];

/// Evidence that a failed `gh` write sent no request, so it is safely
/// `failed` rather than `outcome_unknown`.
///
/// Two signatures qualify, both on gh's generic exit status 1 with complete
/// stderr. Argument parsing: the first stderr line is one of
/// [`GH_ARGUMENT_PARSE_ERRORS`] and the command is a built-in gh command
/// (`builtin`: the broker recognised its shape, so it is not an extension
/// or alias that could print anything). Connection: a `gh api` call without
/// `--paginate` -- exactly one request -- whose error says the connection was
/// never established: gh's own DNS message, Go's `dial tcp` (DNS, refused,
/// unreachable, dial timeout, proxy dial), or a certificate or handshake
/// timeout, all of which happen before the request is written. Any HTTP
/// status in stderr means a request reached a server and disqualifies it.
/// Multi-request commands stay unknown: the failed request may follow a
/// mutation that landed. Read or reset errors, response timeouts and any
/// other TLS error stay unknown: they can follow a request that was sent.
fn classify_github_unsent_request(
    args: &[String],
    builtin: bool,
    exit_code: Option<i32>,
    stderr: &[u8],
) -> Option<serde_json::Value> {
    if exit_code != Some(1) {
        return None;
    }
    let stderr = String::from_utf8_lossy(stderr);
    let first_line = stderr.lines().find(|line| !line.trim().is_empty())?.trim();
    // Only the matched prefix is journaled: the rest of the line can echo
    // an argument verbatim, and arguments may carry secrets.
    if builtin
        && let Some(prefix) = GH_ARGUMENT_PARSE_ERRORS
            .iter()
            .find(|prefix| first_line.starts_with(**prefix))
    {
        return Some(json!({
            "failure_class": GITHUB_REQUEST_NOT_SENT,
            "remote_outcome": "not_sent",
            "recovery": "fix_arguments",
            "evidence": { "signature": "argument_parse", "parser_error": prefix.trim_end() },
        }));
    }
    let single_request =
        args.first().map(String::as_str) == Some("api") && !gh_api_may_paginate(args);
    if !single_request || !github_http_statuses(&stderr).is_empty() {
        return None;
    }
    let lines = stderr.lines().map(str::trim).collect::<Vec<_>>();
    let signature = if lines
        .iter()
        .any(|line| line.starts_with("error connecting to "))
        && lines.contains(&"check your internet connection or https://githubstatus.com")
    {
        "dns_resolution"
    } else if lines
        .iter()
        .any(|line| line.starts_with("dial tcp ") || line.contains(": dial tcp "))
    {
        "connection_not_established"
    } else if lines.iter().any(|line| {
        line.contains("net/http: TLS handshake timeout")
            || line.contains("tls: failed to verify certificate")
            || line.contains("x509: certificate")
    }) {
        "tls_handshake"
    } else {
        return None;
    };
    Some(json!({
        "failure_class": GITHUB_REQUEST_NOT_SENT,
        "remote_outcome": "not_sent",
        "recovery": "retry",
        "evidence": { "signature": signature },
    }))
}

/// Whether a `gh api` command line may send more than one request.
///
/// `--paginate` in any spelling other than an explicit `--paginate=false`,
/// and `--slurp` (which only works with pagination), count. A boolean value
/// pflag would also read as false (`0`, `f`, ...) still counts: erring
/// towards "may paginate" only keeps a write unknown.
fn gh_api_may_paginate(args: &[String]) -> bool {
    args.iter().any(|arg| {
        arg == "--paginate"
            || arg == "--slurp"
            || arg.starts_with("--slurp=")
            || arg
                .strip_prefix("--paginate=")
                .is_some_and(|value| value != "false")
    })
}

fn classify_github_unsent_request_if_complete(
    args: &[String],
    builtin: bool,
    exit_code: Option<i32>,
    stderr: &[u8],
    stderr_truncated: bool,
) -> Option<serde_json::Value> {
    if stderr_truncated {
        return None;
    }
    classify_github_unsent_request(args, builtin, exit_code, stderr)
}

/// The phase-telemetry counter for how a failed remote write was settled.
///
/// `*_by_remote_read` only when the journal shows a post-failure remote
/// observation decided it: the push re-read recorded what each destination
/// held, or the create observation listed the collection. Anything else
/// (a URL `gh` printed, a future path that sets no `failure_class`) is
/// counted as `*_other` rather than claimed as a remote read.
fn failed_remote_write_outcome(
    status: OperationStatus,
    details: &serde_json::Value,
) -> &'static str {
    let settled_by_remote_read = details["push_reconciliation"]["evidence"]["destinations"]
        .is_array()
        || details["create_reconciliation"]["evidence"]["source"] == "post_create_observation";
    match details["failure_class"].as_str() {
        Some(PUSH_FAILED_BEFORE_REMOTE_REFS) => "remote_write_failed_before_remote_refs",
        Some(GITHUB_REQUEST_NOT_SENT) => "remote_write_failed_request_not_sent",
        Some("github_refused") => "remote_write_failed_refused",
        Some("repeatable_fetch_failed") => "remote_write_failed_repeatable_fetch",
        _ => match status {
            OperationStatus::Failed if settled_by_remote_read => {
                "remote_write_failed_by_remote_read"
            }
            OperationStatus::Failed => "remote_write_failed_other",
            OperationStatus::Succeeded if settled_by_remote_read => {
                "remote_write_succeeded_by_remote_read"
            }
            OperationStatus::Succeeded => "remote_write_succeeded_other",
            OperationStatus::OutcomeUnknown => "remote_write_outcome_unknown",
            _ => "remote_write_outcome_other",
        },
    }
}

/// Whether every URL `remote` pushes to is reached through a transport built
/// into Git (ssh, http(s), git, file or a local path), so that the push's
/// ref listing runs only Git's own code.
///
/// A remote helper -- `<helper>::<address>`, a URL scheme Git hands to
/// `git-remote-<scheme>`, `ext::`, or `remote.<name>.vcs` -- runs arbitrary
/// code while listing refs, so a push through one proves nothing by where it
/// died. The URLs are Git's effective push URLs (`remote get-url --push
/// --all`, rewrites applied), read raw: the resolved target keeps only a
/// sanitized spelling that drops a helper prefix. Any read that fails counts
/// as not built-in.
fn push_remote_uses_builtin_transports(cwd: &Path, remote: &str) -> bool {
    let Ok(repo) = crate::GitRepo::discover(cwd) else {
        return false;
    };
    if repo.config_get(&format!("remote.{remote}.vcs")).is_some() {
        return false;
    }
    let Ok(urls) = repo.remote_push_urls(remote) else {
        return false;
    };
    !urls.is_empty() && urls.iter().all(|url| is_builtin_transport_url(url))
}

/// Git's own transport selection (`transport_get`), restricted to transports
/// that need no helper beyond the ones Git ships for HTTP.
fn is_builtin_transport_url(url: &str) -> bool {
    // A leading run of URL-scheme characters followed by `::` names a remote
    // helper, whatever follows (`ext::`, `gcrypt::rsync://...`).
    let scheme_len = url
        .bytes()
        .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(*byte, b'+' | b'-' | b'.'))
        .count();
    if url.is_empty() || url[scheme_len..].starts_with("::") {
        return false;
    }
    match url.split_once("://") {
        Some((scheme, _)) => {
            scheme.len() == scheme_len
                && ["http", "https", "ssh", "git+ssh", "ssh+git", "git", "file"]
                    .iter()
                    .any(|builtin| scheme.eq_ignore_ascii_case(builtin))
        }
        // `host:path` is SSH; anything else is a local path.
        None => true,
    }
}

/// Whether a failed push provably sent no ref update: its trace ended inside
/// the ref listing ([`GitTransferTrace::ended_before_remote_refs_listed`])
/// and every push URL uses a built-in transport.
fn push_provably_sent_no_update(
    args: &[String],
    trace: Option<&GitTransferTrace>,
    cwd: &Path,
    remote: Option<&str>,
) -> bool {
    is_push(args)
        && trace.is_some_and(GitTransferTrace::ended_before_remote_refs_listed)
        // Read only on this rare path, after the trace already qualified.
        && remote.is_some_and(|remote| push_remote_uses_builtin_transports(cwd, remote))
}

fn classify_github_refusal_if_complete(
    args: &[String],
    exit_code: Option<i32>,
    stderr: &[u8],
    stderr_truncated: bool,
) -> Option<serde_json::Value> {
    if stderr_truncated {
        return None;
    }
    classify_github_refusal(args, exit_code, stderr)
}

/// Decide whether a failed `gh` create nevertheless created something.
///
/// The same shape as [`reconcile_failed_push`]: observe external state, then
/// classify, and record what was observed. Two independent kinds of evidence
/// answer it and the stronger one wins. `gh` prints the new resource's URL once
/// the API call has returned, so a URL on stdout is proof even when the process
/// then exits non-zero. When stdout is silent the repository itself is asked,
/// and the watermark taken before the run is what separates what this run
/// created from what was already there.
///
/// Every path that cannot see far enough records a named reason and stays
/// unknown rather than guessing, because it is a wrong "failed" that makes a
/// blind retry look safe (#184).
#[cfg(test)]
fn reconcile_failed_github_create(
    cwd: &Path,
    repository: &str,
    planning: &CreatePlanning,
    stdout: &[u8],
) -> Option<(OperationStatus, serde_json::Value)> {
    reconcile_failed_github_create_with_deadline(
        cwd,
        repository,
        planning,
        stdout,
        false,
        AdmissionDeadline::start(QueueWait::Forever),
    )
    .ok()
    .flatten()
}

fn reconcile_failed_github_create_with_deadline(
    cwd: &Path,
    repository: &str,
    planning: &CreatePlanning,
    stdout: &[u8],
    stdout_truncated: bool,
    deadline: AdmissionDeadline,
) -> Result<Option<(OperationStatus, serde_json::Value)>, BrokerOpError> {
    let CreatePlanning::Planned(plan) = planning else {
        return Ok(planning.journal_value().map(|mut value| {
            value["evidence"] = json!({
                "classification": "unknown",
                "reason": "create_plan_unavailable",
            });
            (OperationStatus::OutcomeUnknown, value)
        }));
    };
    let mut value = planning.journal_value().expect("planned create");
    if let Some(created) = created_resource_url_if_complete(
        &String::from_utf8_lossy(stdout),
        repository,
        stdout_truncated,
    ) {
        value["evidence"] = json!({
            "classification": "succeeded",
            "source": "command_output",
            "created": created,
        });
        return Ok(Some((OperationStatus::Succeeded, value)));
    }
    let Some(watermark) = plan.watermark else {
        value["evidence"] = json!({
            "classification": "unknown",
            "reason": "pre_create_number_watermark_unavailable",
        });
        return Ok(Some((OperationStatus::OutcomeUnknown, value)));
    };
    let Some(listed) = github_list_within(
        &plan.collection,
        repository,
        &["number", "url", plan.identity_field.as_str()],
        CREATE_OBSERVATION_LIMIT,
        cwd,
        deadline,
        "observing GitHub create after failure",
    )?
    else {
        value["evidence"] = json!({
            "classification": "unknown",
            "reason": "post_create_repository_evidence_unavailable",
        });
        return Ok(Some((OperationStatus::OutcomeUnknown, value)));
    };
    let (status, evidence) = classify_create_observation(plan, watermark, &listed);
    value["evidence"] = evidence;
    Ok(Some((status, value)))
}

/// Read a listing of the collection, newest first, for the planned create.
///
/// Kept apart from the `gh` call so the question it answers -- what does this
/// listing prove? -- can be asked of any listing, including the ones a test
/// writes by hand.
fn classify_create_observation(
    plan: &CreatePlan,
    watermark: i64,
    listed: &[serde_json::Value],
) -> (OperationStatus, serde_json::Value) {
    let identity_field = plan.identity_field.as_str();
    if let Some(created) = listed.iter().find(|entry| {
        entry["number"]
            .as_i64()
            .is_some_and(|number| number > watermark)
            && entry[identity_field].as_str() == Some(plan.identity.as_str())
    }) {
        return (
            OperationStatus::Succeeded,
            json!({
                "classification": "succeeded",
                "source": "post_create_observation",
                "created": created["url"],
                "number": created["number"],
            }),
        );
    }
    // The listing is newest first, so its last entry is the oldest it reached.
    // A full page that never got back to the watermark leaves a gap the create
    // could be hiding in, and "absent from the page" is then not "not created".
    let reached_watermark = listed.len() < CREATE_OBSERVATION_LIMIT
        || listed
            .last()
            .and_then(|entry| entry["number"].as_i64())
            .is_some_and(|oldest| oldest <= watermark);
    if !reached_watermark {
        return (
            OperationStatus::OutcomeUnknown,
            json!({
                "classification": "unknown",
                "reason": "post_create_listing_did_not_reach_the_watermark",
                "watermark": watermark,
            }),
        );
    }
    (
        OperationStatus::Failed,
        json!({
            "classification": "failed",
            "source": "post_create_observation",
            "watermark": watermark,
        }),
    )
}

/// How a provider's CLI is spelled on disk. Not `OperationProvider::as_str`,
/// which is the wire spelling stored in the journal: that says `github` where
/// the binary is `gh`.
fn provider_executable(provider: OperationProvider) -> &'static str {
    match provider {
        OperationProvider::Git => "git",
        OperationProvider::Github => "gh",
    }
}

/// The binary that performs a coordinated operation.
///
/// The git arm is [`crate::git::git_command`] -- the probed binary -- and
/// never `Command::new("git")`. Until #179's review this was the one spawn in
/// the crate that still resolved its own executable through PATH, and it was
/// invisible to any audit grepping for `Command::new("git")` because the
/// literal had been factored into a `match` on the provider. Extracting it
/// here is half the fix: the choice now has a name, a doc comment, and a test.
///
/// Sharing the *name* with the pre-push dry run is not enough. On a machine
/// whose wrapper the probe rejects, the check would run the trusted binary and
/// the mutation a different one -- verifying one command and performing
/// another, which is the shape of every defect #176 and #178 were about -- and
/// the `--no-verify` this function's caller appends then removes the pre-push
/// hook that was the last thing able to notice.
pub(super) fn provider_command(provider: OperationProvider) -> Command {
    match provider {
        OperationProvider::Git => crate::git::git_command(),
        OperationProvider::Github => github_command(),
    }
}

/// Variables a coordinated `gh` (and any `git` it starts) may inherit: auth,
/// locale, proxies and certificates. Everything else is dropped, because gh
/// and git turn variables into commands (`GH_BROWSER`, `EDITOR`, `PAGER`,
/// `GIT_SSH_COMMAND`, `GIT_CONFIG_*` ...) or into another target (`GH_HOST`,
/// `GH_CONFIG_DIR`, `GIT_DIR` ...), either of which bypasses the branch guard
/// (#393). `PATH` and `HOME` are set, not inherited. `AETHYME_*` is the
/// broker's own namespace.
const GH_INHERITED_ENV: &[&str] = &[
    "USER",
    "LOGNAME",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "NO_PROXY",
    "no_proxy",
    "ALL_PROXY",
    "all_proxy",
];

/// The only directories gh, and the git gh starts, are taken from. The
/// caller's `PATH` never chooses either binary (#393).
const TRUSTED_TOOL_DIRS: &[&str] = &["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"];

static GH_PROGRAM: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();

/// Where gh is looked up. Release builds use only [`TRUSTED_TOOL_DIRS`].
/// Debug builds, which only the test suite runs, also search `PATH` first,
/// so a fixture can stand in a fake gh; installed binaries are release builds.
fn gh_search_dirs(include_path: bool) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if include_path && let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    dirs.extend(TRUSTED_TOOL_DIRS.iter().map(PathBuf::from));
    dirs
}

/// The first `name` in `dirs` that canonicalizes to a regular executable
/// file owned by root or the current user and writable by neither group nor
/// others.
fn trusted_tool(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    dirs.iter().find_map(|dir| {
        let resolved = dir.join(name).canonicalize().ok()?;
        let metadata = std::fs::metadata(&resolved).ok()?;
        let mode = metadata.permissions().mode();
        (metadata.is_file()
            && mode & 0o111 != 0
            && mode & 0o022 == 0
            && (metadata.uid() == 0 || metadata.uid() == uid))
            .then_some(resolved)
    })
}

/// The gh binary, resolved once from [`gh_search_dirs`].
fn gh_program() -> Option<&'static PathBuf> {
    GH_PROGRAM
        .get_or_init(|| trusted_tool("gh", &gh_search_dirs(cfg!(debug_assertions))))
        .as_ref()
}

/// The invoking user's home directory from the passwd database, not `HOME`,
/// so a relocated `HOME` cannot supply gh or git configuration.
fn passwd_home() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;
    let mut buffer = vec![0_u8; 16 * 1024];
    // SAFETY: `passwd` is a plain C struct of pointers and integers, for which
    // all-zero bytes are a valid (empty) value; getpwuid_r overwrites it.
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: `getpwuid_r` writes only into `entry` and `buffer`, both owned
    // here and sized as passed; `result` is null or points at `entry`.
    let status = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut entry,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut result,
        )
    };
    if status != 0 || result.is_null() || entry.pw_dir.is_null() {
        return None;
    }
    // SAFETY: `pw_dir` points into `buffer`, NUL-terminated by getpwuid_r.
    let dir = unsafe { std::ffi::CStr::from_ptr(entry.pw_dir) };
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes())))
}

pub(crate) fn github_command() -> Command {
    let program = gh_program()
        .cloned()
        .unwrap_or_else(|| PathBuf::from("/nonexistent/gh"));
    let mut command = Command::new(&program);
    command.env_clear();
    for (key, value) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if GH_INHERITED_ENV.contains(&name.as_ref()) || name.starts_with("AETHYME_") {
            command.env(&key, &value);
        }
    }
    // gh finds git, and anything else it starts, only in the trusted
    // directories.
    command.env("PATH", TRUSTED_TOOL_DIRS.join(":"));
    if let Some(home) = passwd_home() {
        command.env("HOME", home);
    }
    // gh's settings may name a browser, editor or pager command; the
    // environment overrides them. The git gh starts reads no system or
    // global configuration, and the repository's own cannot name a hook
    // directory, an ssh command or an fsmonitor to run.
    command
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_PAGER", "cat")
        .env("GH_BROWSER", "false")
        .env("GH_EDITOR", "false")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        // An empty `credential.helper` resets the helper list, so a helper
        // the repository's config names never runs. `include.path` cannot be
        // switched off this way; it is a known limit.
        .env("GIT_CONFIG_COUNT", "5")
        .env("GIT_CONFIG_KEY_0", "core.hooksPath")
        .env("GIT_CONFIG_VALUE_0", "/dev/null")
        .env("GIT_CONFIG_KEY_1", "core.sshCommand")
        .env("GIT_CONFIG_VALUE_1", "ssh")
        .env("GIT_CONFIG_KEY_2", "core.fsmonitor")
        .env("GIT_CONFIG_VALUE_2", "false")
        .env("GIT_CONFIG_KEY_3", "credential.helper")
        .env("GIT_CONFIG_VALUE_3", "")
        .env("GIT_CONFIG_KEY_4", "protocol.file.allow")
        .env("GIT_CONFIG_VALUE_4", "never");
    command
}

/// Do not let inherited command-scope Git config change what a coordinated
/// pre-push hook check verifies relative to the real push.
pub(super) fn remove_inherited_git_config_overrides(command: &mut Command) {
    command
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT");
}

/// `gh` flags that take a value, in any of the commands whose file
/// arguments [`gh_file_arguments`] reads. Their value is skipped, so text such
/// as `--title -F` is never mistaken for a flag. A value flag missing here
/// lets its value be read as a flag again; a switch listed here would hide the
/// argument after it, which is why per-command switches are carved out in
/// [`gh_command_switches`].
const GH_VALUE_FLAGS: &[&str] = &[
    "-R",
    "--repo",
    "--hostname",
    "-t",
    "--title",
    "-b",
    "--body",
    "-B",
    "--base",
    "-H",
    "--head",
    "--header",
    "-l",
    "--label",
    "--add-label",
    "--remove-label",
    "-a",
    "--assignee",
    "--add-assignee",
    "--remove-assignee",
    "-r",
    "--reviewer",
    "--add-reviewer",
    "--remove-reviewer",
    "-m",
    "--milestone",
    "-p",
    "--project",
    "--add-project",
    "--remove-project",
    "-T",
    "--template",
    "-q",
    "--jq",
    "-X",
    "--method",
    "--raw-field",
    "--cache",
    "--preview",
    "-n",
    "--notes",
    "--notes-start-tag",
    "--target",
    "--discussion-category",
    "--attach",
    "-c",
    "--comment",
    "-s",
    "--state",
    "-S",
    "--search",
    "-L",
    "--limit",
    "-A",
    "--author",
    "--json",
    "--ref",
    "--subject",
    "--match-head-commit",
    "--author-email",
];

/// Flags in [`GH_VALUE_FLAGS`] that are switches under one command:
/// `gh pr merge` (`--merge`, `--rebase`, `--squash`) and `gh pr review`
/// (`--approve`, `--comment`, `--request-changes`).
fn gh_command_switches(subcommand: Option<(&str, &str)>) -> &'static [&'static str] {
    match subcommand {
        Some(("pr", "merge")) => &["-m", "-r", "-s"],
        Some(("pr", "review")) => &["-a", "-c", "--comment", "-r"],
        _ => &[],
    }
}

/// Whether `flag` takes the next argument as its value here. `-f` is
/// `--raw-field` under `api` and `workflow` but `--fill`, a switch, under
/// `pr create`.
fn gh_flag_takes_value(flag: &str, typed_fields: bool, subcommand: Option<(&str, &str)>) -> bool {
    if flag == "-f" {
        return typed_fields;
    }
    !gh_command_switches(subcommand).contains(&flag) && GH_VALUE_FLAGS.contains(&flag)
}

/// Whether `-F` is the body (or release-notes) file flag for this command.
/// Under `api` and `workflow` it is a typed field; elsewhere it may not exist.
fn gh_short_flag_is_body_file(command: Option<(&str, &str)>) -> bool {
    matches!(
        command,
        Some(("pr", "create" | "edit" | "comment" | "review" | "merge"))
            | Some(("issue", "create" | "edit" | "comment"))
            | Some(("release", "create" | "edit"))
    )
}

/// The files a `gh` command will read itself, as `(flag, path)` pairs.
///
/// `--body-file` and `--notes-file` read a file in every command that has
/// them; `-F` is that same flag only under the `pr`, `issue` and `release`
/// actions that take a body (see [`gh_short_flag_is_body_file`]). Under
/// `api`, `--input` names a file; under `api` and `workflow`, `-F key=@path`
/// reads one while `-F key=value` does not. `-` means standard input.
///
/// The scan is position-aware: the value of a value-taking flag
/// ([`GH_VALUE_FLAGS`]) is skipped, so `--title -F` names no file, and nothing
/// after `--` is a flag.
fn gh_file_arguments(args: &[String]) -> Vec<(String, String)> {
    let subcommand = gh_subcommand(args);
    let command = subcommand.map(|(command, _)| command);
    let api = args.first().is_some_and(|first| first == "api") || command == Some("api");
    let typed_fields = api || command == Some("workflow");
    let short_body_file = !typed_fields && gh_short_flag_is_body_file(subcommand);
    let mut files = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            break;
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_owned())),
            // pflag's attached shorthand, `-Fbody.md` or `-F=body.md`.
            _ if arg.len() > 2 && arg.starts_with("-F") => {
                let value = &arg[2..];
                (
                    "-F",
                    Some(value.strip_prefix('=').unwrap_or(value).to_owned()),
                )
            }
            _ => (arg.as_str(), None),
        };
        let field = match flag {
            "--body-file" | "--notes-file" => false,
            "--input" if api => false,
            "-F" | "--field" if typed_fields => true,
            "-F" if short_body_file => false,
            _ => {
                if inline.is_none() && gh_flag_takes_value(flag, typed_fields, subcommand) {
                    iter.next();
                }
                continue;
            }
        };
        let Some(value) = inline.or_else(|| iter.next().cloned()) else {
            break;
        };
        let path = if field {
            match value.split_once("=@") {
                Some((_, path)) => path.to_owned(),
                None => continue,
            }
        } else {
            value
        };
        if path != "-" {
            files.push((flag.to_owned(), path));
        }
    }
    files
}

/// Refuse a GitHub write whose file argument is missing, a directory or an
/// empty regular file, before anything is journaled. `gh` reads these files
/// itself and exits 1 when one is missing -- the same status it uses after an
/// API error that may follow a partial write -- so the broker cannot tell
/// the two apart afterwards, and such a typo used to be journaled
/// `outcome_unknown` and write-block the repository. Pipes and other special
/// files (process substitution, `/dev/stdin`) are accepted unread.
fn validate_gh_file_arguments(args: &[String], cwd: &Path) -> Result<(), BrokerOpError> {
    for (flag, path) in gh_file_arguments(args) {
        let problem = match std::fs::metadata(cwd.join(&path)) {
            Err(error) => Some(format!("cannot be read ({error})")),
            Ok(metadata) if metadata.is_dir() => Some("is a directory".to_owned()),
            Ok(metadata) if metadata.is_file() && metadata.len() == 0 => {
                Some("is empty".to_owned())
            }
            Ok(_) => None,
        };
        if let Some(problem) = problem {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: format!(
                    "{flag} {path:?} {problem}; nothing was journaled or sent to GitHub. Write the file, then run the same command again"
                ),
            });
        }
    }
    Ok(())
}

fn redacted_command(provider: OperationProvider, args: &[String]) -> Result<String, BrokerOpError> {
    let sensitive_flags = [
        "-m",
        "--message",
        "--body",
        "--body-file",
        "--title",
        "--notes",
        "--notes-file",
        "--description",
        "--token",
        "--password",
        "--client-secret",
        "--value",
        "-f",
        "-F",
        "--field",
        "--raw-field",
        "--input",
    ];
    // These two non-secret selectors are retained only for the exact
    // allowlisted review-thread GraphQL mutations. The body stays redacted.
    let retained_review_thread_fields = (provider == OperationProvider::Github)
        .then(|| crate::gh_ref_guard::review_thread_mutation_fields(args))
        .flatten()
        .map(|(_, indices)| indices);
    let mut redacted = vec![provider_executable(provider).to_string()];
    let mut hide_next = false;
    let mut pending: Option<fn(&str) -> String> = None;
    for (index, arg) in args.iter().enumerate() {
        if hide_next {
            if retained_review_thread_fields.is_some_and(|fields| fields.contains(&index)) {
                redacted.push(arg.clone());
            } else if retained_review_thread_fields.is_some() && arg.starts_with("body=") {
                // Keep the GraphQL field name so a journaled reply remains
                // parseable for lock-scope recovery, while dropping its text.
                redacted.push("body=[REDACTED]".into());
            } else {
                redacted.push("[REDACTED]".into());
            }
            hide_next = false;
            continue;
        }
        if let Some(redact) = pending.take() {
            redacted.push(redact(arg));
            continue;
        }
        if provider == OperationProvider::Git && (arg == "-c" || arg == "--config-env") {
            redacted.push(arg.clone());
            pending = Some(redact_config_assignment);
        } else if provider == OperationProvider::Git && arg.starts_with("--config-env=") {
            let assignment = &arg["--config-env=".len()..];
            redacted.push(format!(
                "--config-env={}",
                redact_config_assignment(assignment)
            ));
        } else if provider == OperationProvider::Git && arg.starts_with("-c") {
            redacted.push(format!("-c{}", redact_config_assignment(&arg[2..])));
        } else if provider == OperationProvider::Github && (arg == "-H" || arg == "--header") {
            redacted.push(arg.clone());
            pending = Some(redact_header);
        } else if provider == OperationProvider::Github && arg.starts_with("--header=") {
            redacted.push(format!(
                "--header={}",
                redact_header(&arg["--header=".len()..])
            ));
        } else if provider == OperationProvider::Github && arg.starts_with("-H") {
            redacted.push(format!("-H{}", redact_header(&arg[2..])));
        } else if sensitive_flags.contains(&arg.as_str()) {
            redacted.push(arg.clone());
            hide_next = true;
        } else if sensitive_flags
            .iter()
            .any(|flag| arg.starts_with(&format!("{flag}=")))
        {
            let flag = arg.split('=').next().unwrap_or(arg);
            redacted.push(format!("{flag}=[REDACTED]"));
        } else if arg.contains("://") && arg.contains('@') {
            redacted.push("[REDACTED_URL]".into());
        } else {
            redacted.push(arg.clone());
        }
    }
    Ok(serde_json::to_string(&redacted)?)
}

/// Redact the value of a Git `key=value` configuration assignment whose key
/// can carry a credential: any `*extraheader` (`http.extraHeader`,
/// `http.<url>.extraHeader`), or a key naming an authorization, token, or
/// password. The key survives so the journal still shows which setting the
/// command overrode.
fn redact_config_assignment(assignment: &str) -> String {
    let Some((key, _value)) = assignment.split_once('=') else {
        return assignment.to_string();
    };
    let lowered = key.to_ascii_lowercase();
    let sensitive = ["extraheader", "authorization", "token", "password"]
        .iter()
        .any(|needle| lowered.contains(needle));
    if sensitive {
        format!("{key}=[REDACTED]")
    } else {
        assignment.to_string()
    }
}

/// Redact the value of a `gh api -H "Name: value"` header that can carry a
/// credential: `Authorization`, `Proxy-Authorization`, or any header whose
/// name contains `token`. The header name survives.
fn redact_header(header: &str) -> String {
    let Some((name, _value)) = header.split_once(':') else {
        return header.to_string();
    };
    let lowered = name.trim().to_ascii_lowercase();
    let sensitive =
        lowered == "authorization" || lowered == "proxy-authorization" || lowered.contains("token");
    if sensitive {
        format!("{name}: [REDACTED]")
    } else {
        header.to_string()
    }
}

pub(super) fn is_github_pull_request_merge(args: &[String]) -> bool {
    args.first().map(String::as_str) == Some("pr")
        && args.get(1).map(String::as_str) == Some("merge")
}

fn tracking_upstream_parts(upstream: &str) -> Option<(&str, &str)> {
    upstream
        .strip_prefix("refs/remotes/")
        .unwrap_or(upstream)
        .split_once('/')
        .filter(|(remote, branch)| !remote.is_empty() && !branch.is_empty())
}

fn deferred_post_merge_cleanup(
    upstream_ref: Option<String>,
    fetch_operation_id: Option<i64>,
    explanation: &str,
    next_action: Option<String>,
) -> PostMergeCleanupReport {
    PostMergeCleanupReport {
        state: PostMergeCleanupState::Deferred,
        upstream_ref,
        fetch_operation_id,
        cleanup: None,
        explanation: explanation.into(),
        next_action,
    }
}

impl Broker {
    fn describe_prepared_operation_wait(
        &mut self,
        operation_id: i64,
        holder: LockHolderInfo,
        blocked_scope: &str,
        enqueued_at: i64,
        waiting_started_at: i64,
    ) -> Result<String, BrokerOpError> {
        let mut details: serde_json::Value = serde_json::from_str(&coordination_wait_details(
            &holder,
            enqueued_at,
            waiting_started_at,
        ))
        .expect("coordination wait details are JSON");
        details["coordination_wait"]["blocked_scope"] = json!(blocked_scope);
        details["coordination_wait"]["safe_next_action"] = if holder.operation_id.is_some() {
            json!(
                "inspect the holder operation; a local broker commit may proceed in its own session"
            )
        } else {
            json!(
                "inspect live coordination waits for the blocked scope; the holder is not identified, so do not resolve a journal row by inference"
            )
        };
        details["coordination_wait"]["missing_evidence"] =
            json!("the matching operation lock has not been released");
        self.store()
            .annotate_prepared_operation(operation_id, &details.to_string())?;
        Ok(holder.description)
    }

    /// Return a bounded, read-only coordination measurement snapshot. The
    /// lock policy intentionally stays unchanged until this evidence shows
    /// that repository-wide contention remains material after local hooks are
    /// moved outside the lock.
    pub fn coordinated_operation_stats(
        &mut self,
        repository: Option<&str>,
        limit: u32,
    ) -> Result<crate::OperationStats, BrokerOpError> {
        Ok(crate::operation_stats::from_store(
            self.store(),
            repository,
            limit,
        )?)
    }

    pub fn show_coordinated_operation(
        &mut self,
        operation_id: i64,
    ) -> Result<OperationShowReport, BrokerOpError> {
        let operation = self.store().coordinated_operation(operation_id)?.ok_or(
            crate::BrokerError::CoordinatedOperationNotFound(operation_id),
        )?;
        let mut report = OperationShowReport::from_operation(operation);
        if outcome_journal::outcome_journal_pending(self.store().db_path(), operation_id) {
            report.outcome_journal = "pending";
        }
        Ok(report)
    }

    /// Settle the session's own `outcome_unknown` rescue pushes from
    /// `ls-remote` of their exact ref, before the close path asks whether an
    /// operation of the session is unresolved. Without it a dead session's
    /// ambiguous rescue would keep it open forever: other sessions skip the
    /// row and nothing else retries it. Returns how many rows settled. The
    /// read is the one admission performs; a remote that does not answer
    /// leaves the row unknown.
    pub(crate) fn settle_own_rescue_rows(
        &mut self,
        session_id: i64,
        deadline: Option<std::time::Instant>,
    ) -> usize {
        let Ok(target) = self.repo_handle().resolve_remote_target("origin", None) else {
            return 0;
        };
        let Ok(rows) = self
            .store_ref()
            .unresolved_coordinated_operations(&target.coordination_key)
        else {
            return 0;
        };
        let rows = rows
            .into_iter()
            .filter(|operation| {
                operation.session_id == session_id
                    && operation.status == OperationStatus::OutcomeUnknown
                    && own_rescue_ref(operation).is_some()
            })
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return 0;
        }
        let _span = crate::phase_telemetry::span("session_rescue_settle");
        let mut settled = 0;
        for operation in rows {
            let left = deadline
                .map(|deadline| deadline.saturating_duration_since(std::time::Instant::now()));
            if left.is_some_and(|left| left < Duration::from_secs(1)) {
                break;
            }
            let budget = left.map_or(Duration::from_secs(15), |left| {
                left.min(Duration::from_secs(15))
            });
            let admission = AdmissionDeadline::start_with_budget(Some(budget));
            if try_reconcile_session_push(self, &operation, admission).unwrap_or(false) {
                settled += 1;
                crate::phase_telemetry::add("session_rescue_row_settled", Duration::ZERO);
            }
        }
        settled
    }

    pub fn run_coordinated_operation(
        &mut self,
        request: CoordinatedCommand,
    ) -> Result<CoordinatedOperationReport, BrokerOpError> {
        self.run_coordinated_operation_with_wait(request, QueueWait::Forever)
    }

    /// As [`Self::run_coordinated_operation`], but bounding how long the caller
    /// is willing to queue for the repository write lock.
    pub fn run_coordinated_operation_with_wait(
        &mut self,
        request: CoordinatedCommand,
        queue_wait: QueueWait,
    ) -> Result<CoordinatedOperationReport, BrokerOpError> {
        let session = self.store().session(request.session_id)?;
        if session.status.is_closed() {
            return Err(BrokerOpError::ClosedSessionOperation {
                session_id: session.id,
                repository_root: self.main_root().display().to_string(),
            });
        }
        if let Some(requested) = request.repository.as_deref() {
            refuse_session_repository_mismatch(
                session.id,
                Path::new(&session.worktree_path),
                requested,
            )?;
        }
        let should_cleanup_after_merge = request.provider == OperationProvider::Github
            && is_github_pull_request_merge(&request.args);
        let session_id = request.session_id;
        let repository = request.repository.clone();
        let mut report = self.run_coordinated_operation_at_with_hooks(
            request,
            Path::new(&session.worktree_path),
            queue_wait,
            || Ok(()),
            |_, _| Ok(None),
        )?;
        if report.ok() {
            self.note_session_branch_push(&session, &report);
        }
        if report.ok() && should_cleanup_after_merge {
            report.post_merge_cleanup = Some(
                self.cleanup_after_github_pull_request_merge(session_id, repository.as_deref()),
            );
            // The cleanup above fetches the upstream first, so the default
            // branch now carries the merge and the landing is findable. A
            // squash rewrites the SHA, so without this the session's own work
            // would look unsubmitted forever (#152).
            report.representing_commit = self.note_merge_time_representation(session_id, None);
            self.mark_queue_landed_after_merge(session_id);
        }
        Ok(report)
    }

    /// Nothing promotes a session's queue rows in a repository that does not
    /// promote, so the merge just fetched is what makes them terminal: once
    /// the default branch holds the session's work, its verified rows become
    /// `externally_landed` and retention can prune them. Best effort: a
    /// failure leaves the rows verified and is reported on stderr.
    fn mark_queue_landed_after_merge(&mut self, session_id: i64) {
        let Ok(session) = self.store().session(session_id) else {
            return;
        };
        let Some(head) = self.repo_handle().resolve_ref(&session.branch) else {
            return;
        };
        match self.default_branch_landing(&head, None, &[]) {
            Ok(Some(landing)) => crate::warn_unrecorded(
                "mark the merged session's queue entries landed",
                self.mark_landed_queue_entries(session_id, &head, &landing),
            ),
            Ok(None) => {}
            Err(error) => crate::warn_unrecorded::<(), _>(
                "check where the merged session's work landed",
                Err(error),
            ),
        }
    }

    fn cleanup_after_github_pull_request_merge(
        &mut self,
        session_id: i64,
        repository: Option<&str>,
    ) -> PostMergeCleanupReport {
        let Some(repository) = repository else {
            return deferred_post_merge_cleanup(
                None,
                None,
                "the successful GitHub merge had no canonical repository assertion",
                None,
            );
        };
        let Some((upstream_ref, _)) = self.repo_handle().tracking_upstream() else {
            return deferred_post_merge_cleanup(
                None,
                None,
                "the primary branch has no configured fetched upstream",
                None,
            );
        };
        let Some((remote, branch)) = tracking_upstream_parts(&upstream_ref) else {
            return deferred_post_merge_cleanup(
                Some(upstream_ref.clone()),
                None,
                "the configured upstream is not a remote-tracking branch",
                Some(format!(
                    "aethyme broker advanced integration reconcile --upstream {upstream_ref} --dry-run"
                )),
            );
        };
        let destination = format!("refs/remotes/{remote}/{branch}");
        let source = format!("refs/heads/{branch}");
        let fetch_args = git_scopes::canonical_fetch_args(remote, branch)
            .filter(|args| {
                self.store()
                    .session(session_id)
                    .ok()
                    .is_some_and(|session| {
                        git_scopes::validate_repository(
                            Path::new(&session.worktree_path),
                            args,
                            AdmissionDeadline::start(QueueWait::Seconds(5)),
                            repository,
                            false,
                        )
                        .is_ok()
                    })
            })
            .unwrap_or_else(|| {
                vec![
                    "fetch".into(),
                    remote.to_string(),
                    format!("{source}:{destination}"),
                ]
            });
        let fetch = self.run_coordinated_operation(CoordinatedCommand {
            session_id,
            provider: OperationProvider::Git,
            repository: Some(repository.to_string()),
            resolved_target: None,
            scope: Some(format!("ref:{destination}")),
            declared_effect: None,
            destructive_confirmed: false,
            cross_session: None,
            ref_write_acknowledged: false,
            authorization_reason: Some(
                "refresh the tracked target after an authorized pull-request merge".into(),
            ),
            args: fetch_args,
        });
        let fetch = match fetch {
            Ok(fetch) if fetch.ok() => fetch,
            Ok(fetch) => {
                return deferred_post_merge_cleanup(
                    Some(upstream_ref),
                    Some(fetch.operation.id),
                    "the pull request merged, but refreshing its target branch did not complete successfully",
                    Some(format!(
                        "aethyme broker advanced operations show {}",
                        fetch.operation.id
                    )),
                );
            }
            Err(error) => {
                return deferred_post_merge_cleanup(
                    Some(upstream_ref.clone()),
                    None,
                    &format!(
                        "the pull request merged, but the tracked target could not be refreshed: {error}"
                    ),
                    Some(format!(
                        "aethyme broker advanced integration reconcile --upstream {upstream_ref} --dry-run"
                    )),
                );
            }
        };

        // The default branch just moved: a declared prebuild can start now.
        crate::environments::prebuild::nudge_after_fetch(self.main_root());
        // Nothing lands through integration: local promotion was removed, so
        // there is no layer to clean and the ref is not moved. The default
        // branch fetched above is what new work starts from.
        PostMergeCleanupReport {
            state: PostMergeCleanupState::NotNeeded,
            upstream_ref: Some(upstream_ref),
            fetch_operation_id: Some(fetch.operation.id),
            cleanup: None,
            explanation: "this repository does not promote, so it keeps no integration layer \
                          to clean; the refreshed default branch is the base"
                .into(),
            next_action: None,
        }
    }

    /// A record created before queueing must not linger as prepared when the
    /// operation never started. Best-effort: the caller is already returning the
    /// real failure, and the liveness-aware sweep is the backstop.
    fn resolve_unstarted_operation(&mut self, id: i64, reason: &str) {
        self.resolve_unstarted_operation_with_details(id, json!({ "reason": reason }));
    }

    /// Resolve a write refused while waiting for `key`'s lock, naming the
    /// holder (from the journal, else from the record next to the lock) and
    /// how long this write waited.
    fn resolve_lane_refusal(
        &mut self,
        id: i64,
        reason: &str,
        key: &str,
        holder: LockHolderInfo,
        lock_wait_started_at: Option<i64>,
        lanes: &LaneTelemetry,
    ) {
        let main_root = self.main_root().to_path_buf();
        let holder = with_recorded_holder(holder, &main_root, key);
        self.resolve_unstarted_operation_with_details(
            id,
            lane_refusal_details(reason, key, lock_wait_started_at, lanes, &holder),
        );
    }

    fn resolve_unstarted_operation_with_details(&mut self, id: i64, details: serde_json::Value) {
        let details = details.to_string();
        crate::warn_unrecorded(
            "mark an unstarted coordinated operation failed",
            self.store().transition_coordinated_operation(
                id,
                OperationStatus::Failed,
                None,
                Some(&details),
            ),
        );
    }

    /// Reap prepared write rows whose client process is gone. This runs from
    /// broker open so a dead client is resolved by an independent invocation,
    /// not only when another write happens to reach the same lock.
    pub(crate) fn reap_abandoned_prepared_operations(&mut self) -> Result<usize, BrokerOpError> {
        let pending = self.store().pending_coordinated_operations()?;
        let mut reaped = 0;
        for operation in pending {
            if operation.status != OperationStatus::Prepared || !process_is_gone(operation.pid) {
                continue;
            }
            let mut details = operation
                .details_json
                .as_deref()
                .and_then(|details| serde_json::from_str::<serde_json::Value>(details).ok())
                .filter(serde_json::Value::is_object)
                .unwrap_or_else(|| json!({}));
            details["reason"] = json!("abandoned_before_start");
            details["reaped_by"] = json!("broker_open");
            self.store().transition_coordinated_operation(
                operation.id,
                OperationStatus::Failed,
                None,
                Some(&details.to_string()),
            )?;
            reaped += 1;
        }
        Ok(reaped)
    }

    /// [`git_scopes::auto_resolve_repeatable_fetch`] for a caller that is
    /// about to report the row as blocking: a failure to resolve it is a
    /// warning and leaves today's block in place, never a new error.
    fn auto_resolve_repeatable_fetch(
        &mut self,
        operation: &CoordinatedOperation,
        deadline: Option<std::time::Instant>,
    ) -> bool {
        match git_scopes::auto_resolve_repeatable_fetch(self, operation, deadline) {
            Ok(resolved) => resolved,
            Err(error) => {
                crate::warn_unrecorded(
                    "auto-resolve an interrupted repeatable fetch",
                    Err::<(), _>(error),
                );
                false
            }
        }
    }

    /// Resolve repeatable fetches left `outcome_unknown`, or `running` by a
    /// process that is gone, from broker open. Without this the row would
    /// still be reported as write-blocking until another write reached the
    /// same lock. Bounded: the host ledger is waited on for at most two
    /// seconds per row, and a row that cannot be resolved stays for the
    /// write path to retry.
    pub(crate) fn auto_resolve_abandoned_repeatable_fetches(
        &mut self,
    ) -> Result<usize, BrokerOpError> {
        let pending = self.store().pending_coordinated_operations()?;
        let mut resolved = 0;
        for operation in pending {
            if !git_scopes::records_repeatable_tracking_fetch(&operation) {
                continue;
            }
            let operation = match operation.status {
                OperationStatus::OutcomeUnknown => operation,
                OperationStatus::Running if process_is_gone(operation.pid) => {
                    self.store().transition_coordinated_operation(
                        operation.id,
                        OperationStatus::OutcomeUnknown,
                        operation.exit_code,
                        Some(r#"{"reason":"process_ended_without_outcome"}"#),
                    )?
                }
                _ => continue,
            };
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            if self.auto_resolve_repeatable_fetch(&operation, Some(deadline)) {
                resolved += 1;
            }
        }
        Ok(resolved)
    }

    pub(crate) fn run_coordinated_operation_at(
        &mut self,
        request: CoordinatedCommand,
        cwd: &Path,
    ) -> Result<CoordinatedOperationReport, BrokerOpError> {
        self.run_coordinated_operation_at_with_wait(request, cwd, QueueWait::Forever)
    }

    /// As [`Self::run_coordinated_operation_at`], but bound the complete
    /// operation admission and child process to the caller's wait budget.
    ///
    /// The original helper intentionally keeps the compatibility API's
    /// unbounded behavior. Delivery callers use this form because a remote
    /// fetch, push, or provider query must not leave the broker holding a
    /// repository lane forever when the network stops responding.
    pub(crate) fn run_coordinated_operation_at_with_wait(
        &mut self,
        request: CoordinatedCommand,
        cwd: &Path,
        queue_wait: QueueWait,
    ) -> Result<CoordinatedOperationReport, BrokerOpError> {
        self.run_coordinated_operation_at_with_hooks(
            request,
            cwd,
            queue_wait,
            || Ok(()),
            |_, _| Ok(None),
        )
    }

    /// Decide a gh command's branch-ref write before anything is journaled
    /// (#393): the branches it deletes, and the exact argv to run when the
    /// check binds it (`--match-head-commit` injected for `pr merge -d`).
    /// Every doubt refuses; only an operator's `--destructive
    /// --ref-write-acknowledged` lets an unverifiable command through.
    fn check_gh_ref_write(
        &mut self,
        request: &CoordinatedCommand,
        cwd: &Path,
        github_target: Option<&crate::ResolvedGithubTarget>,
    ) -> Result<(GhRefTargets, Option<Vec<String>>), BrokerOpError> {
        use crate::gh_ref_guard::Verdict;
        let refuse = |why: String| {
            Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: format!(
                    "refusing a gh command that may write a branch ref: {why}. Nothing was run. \
                     Use the exact allowlisted `pr merge`, `api -X DELETE`, or review-thread \
                     GraphQL form. An \
                     unverifiable write can be acknowledged with --destructive \
                     --ref-write-acknowledged only when no shared branch can be involved and the \
                     operator confirmed it touches no other live session's branch"
                ),
            })
        };
        let slug = github_target.map_or("", |target| target.display_slug.as_str());
        let verdict = crate::gh_ref_guard::assess(&request.args, slug);
        let (number, match_head_commit) = match verdict {
            Verdict::NoRefWrite => return Ok((GhRefTargets::default(), None)),
            Verdict::Unverifiable(why)
                if request.ref_write_acknowledged && request.destructive_confirmed =>
            {
                let shared = self.shared_branches();
                if shared.is_empty() {
                    return Ok((GhRefTargets::default(), None));
                }
                return refuse(format!(
                    "{why}; the broker cannot establish that this write avoids shared branch(es): {}",
                    shared.join(", ")
                ));
            }
            Verdict::Unverifiable(why) => return refuse(why),
            // Files land in the working directory, which must be the session
            // worktree's root, never inside a `.git` directory.
            Verdict::DownloadHere => {
                return match self.store().session(request.session_id) {
                    Ok(session) if same_directory(cwd, Path::new(&session.worktree_path)) => {
                        Ok((GhRefTargets::default(), None))
                    }
                    _ => refuse(format!(
                        "a download must run from session {}'s worktree root, not {}",
                        request.session_id,
                        cwd.display()
                    )),
                };
            }
            // It cannot touch a ref, but only in the session's own repository.
            Verdict::SafeWrite => {
                return match verify_github_origin(cwd, github_target) {
                    Ok(_) => Ok((GhRefTargets::default(), None)),
                    Err(why) => refuse(why),
                };
            }
            Verdict::DeleteBranch(branch) => {
                return match verify_github_origin(cwd, github_target) {
                    Ok(_) => Ok((GhRefTargets::rewrite(vec![branch]), None)),
                    Err(why) => refuse(why),
                };
            }
            // Setting a base advances nothing yet, but names the branch a
            // later merge will advance.
            Verdict::PrBase(branch) => {
                return match verify_github_origin(cwd, github_target) {
                    Ok(_) => Ok((GhRefTargets::advance(vec![branch]), None)),
                    Err(why) => refuse(why),
                };
            }
            // Merging the base into the head writes the head branch.
            Verdict::PrUpdateBranch(number) => {
                let target = match verify_github_origin(cwd, github_target) {
                    Ok(target) => target,
                    Err(why) => return refuse(why),
                };
                return match gh_pr_refs(&number, cwd, target) {
                    Ok(refs) => Ok((GhRefTargets::rewrite(vec![refs.head]), None)),
                    Err(why) => refuse(why),
                };
            }
            // Every merge advances its base and may delete its head, with
            // `-d` or the repository's delete-on-merge setting, so both are
            // checked and the head is bound to the commit read here.
            Verdict::PrMerge {
                number,
                match_head_commit,
                ..
            } => (number, match_head_commit),
        };
        let target = match verify_github_origin(cwd, github_target) {
            Ok(target) => target,
            Err(why) => return refuse(why),
        };
        let refs = match gh_pr_refs(&number, cwd, target) {
            Ok(refs) => refs,
            Err(why) => return refuse(why),
        };
        let accepted = crate::merge_acceptance::check(self, request, target, &number, &refs)
            .map_err(|reason| BrokerOpError::InvalidCoordinatedOperation { reason })?;
        self.advise_pr_merge_graph_integrity(request.session_id, cwd, &number, &refs.head_oid);
        // The head may be deleted (rewrite); the base is advanced.
        let targets = GhRefTargets {
            rewrite: vec![refs.head.clone()],
            advance: vec![refs.base.clone()],
            acceptance_candidate: if accepted {
                Some((
                    number.clone(),
                    PullRequestRefs {
                        head: refs.head,
                        base: refs.base,
                        head_oid: refs.head_oid.clone(),
                        base_oid: refs.base_oid,
                    },
                ))
            } else {
                None
            },
        };
        match match_head_commit {
            Some(sha) if sha != refs.head_oid => refuse(format!(
                "--match-head-commit {sha} is not pull request #{number}'s head {}",
                refs.head_oid
            )),
            Some(_) => Ok((targets, None)),
            None => {
                let mut args = request.args.clone();
                args.extend(["--match-head-commit".to_string(), refs.head_oid]);
                Ok((targets, Some(args)))
            }
        }
    }

    /// Graph integrity is advice on the pull-request lane too (#280, #292):
    /// check the head tree the merge lands, record the verdict, and print
    /// its advice. Nothing here can refuse or delay the merge beyond the check
    /// itself; the head is already bound by `--match-head-commit`.
    fn advise_pr_merge_graph_integrity(
        &mut self,
        session_id: i64,
        cwd: &Path,
        number: &str,
        head_oid: &str,
    ) {
        let Ok(checkout) = crate::GitRepo::discover(cwd) else {
            return;
        };
        let main_root = self.main_root_path();
        if crate::GraphIntegrityPolicy::load(checkout.root())
            .is_ok_and(|policy| !policy.enforces_committed_fragments())
        {
            return;
        }
        let Ok(worktree_root_plan) = self.worktree_root_plan() else {
            return;
        };
        let Some(outcome) =
            crate::graph_integrity::verify_commit_for_advice_with_worktree_root_plan(
                &main_root,
                &checkout,
                head_oid,
                &worktree_root_plan,
            )
        else {
            return;
        };
        let recorded = self.store().append_event(
            crate::events::GRAPH_INTEGRITY_CHECKED,
            Some(session_id),
            Some(&crate::events::graph_integrity_checked_payload(&outcome)),
        );
        if let Err(error) = recorded {
            eprintln!("[graph-integrity] could not record the verdict: {error}");
        }
        match outcome.advice() {
            Some(advice) => eprintln!("[graph-integrity] pull request #{number}: {advice}"),
            None => eprintln!(
                "[graph-integrity] pull request #{number}: committed graph is fresh for head {}",
                head_oid.get(..12).unwrap_or(head_oid)
            ),
        }
    }

    /// Branches no session can own and no broker operation may delete or
    /// rewrite: the integration branch, and the default branch as
    /// `origin/HEAD` (or the main checkout's upstream) names it. Exact names
    /// only, resolved from the repository, never from a session record.
    fn shared_branches(&self) -> Vec<String> {
        let mut shared = vec![crate::merge::PromoteConfig::load(&self.main_root_path()).branch];
        match self
            .repo_handle()
            .upstream_default()
            .and_then(|(upstream, _)| {
                upstream
                    .split_once('/')
                    .map(|(_, branch)| branch.to_string())
            }) {
            Some(branch) => shared.push(branch),
            // Unknown default branch: protect both conventional names rather
            // than none. This only ever refuses more; it lets nothing through.
            None => shared.extend(["main".to_string(), "master".to_string()]),
        }
        shared
    }

    /// Refuse a destructive operation on a branch that belongs to another
    /// live session, unless `cross_session` names exactly that session.
    /// Returns the session the caller was allowed to cross into.
    fn refuse_foreign_session_branches(
        &mut self,
        request: &CoordinatedCommand,
        effect: OperationEffect,
        gh_targets: GhRefTargets,
    ) -> Result<Option<i64>, BrokerOpError> {
        let parsed_push = if request.provider == OperationProvider::Git {
            match git_push_branch_targets(&request.args) {
                Ok(parsed) => parsed,
                Err(why) => {
                    return Err(BrokerOpError::InvalidCoordinatedOperation {
                        reason: format!(
                            "cannot safely classify this git push's ref targets ({why}); it may \
                             rewrite a shared or session-owned branch. Nothing was run."
                        ),
                    });
                }
            }
        } else {
            None
        };
        let has_git_branch_targets = parsed_push
            .as_ref()
            .is_some_and(|targets| !targets.all().is_empty());
        if effect != OperationEffect::Destructive
            && gh_targets.is_empty()
            && !has_git_branch_targets
        {
            return match request.cross_session {
                Some(_) => Err(BrokerOpError::InvalidCoordinatedOperation {
                    reason: "--cross-session applies only to a destructive operation".into(),
                }),
                None => Ok(None),
            };
        }
        // Branches this command deletes or rewrites, and branches it only
        // advances (a merge's base).
        // Git: every destination is attributed, but only a deleted or forced
        // one is a rewrite; a plain fast-forward push to main is an advance.
        let git_targets = match request.provider {
            OperationProvider::Git => parsed_push.as_ref().map_or_else(
                || destructive_branch_targets(request.provider, &request.args),
                GitPushBranchTargets::all,
            ),
            OperationProvider::Github => Vec::new(),
        };
        let mut rewrites = match request.provider {
            OperationProvider::Git => parsed_push.as_ref().map_or_else(
                || git_rewritten_branches(&request.args),
                |targets| targets.rewrite.clone(),
            ),
            OperationProvider::Github => Vec::new(),
        };
        let mut advances: Vec<String> = git_targets
            .into_iter()
            .filter(|target| !rewrites.contains(target))
            .collect();
        rewrites.extend(gh_targets.rewrite);
        advances.extend(gh_targets.advance);
        // The default and integration branches are shared: never a session's
        // own, and never deleted or rewritten through the broker. Matching is
        // by exact branch name against the repository's own resolution, never
        // against a session record. Unresolvable means no exemption.
        let shared = self.shared_branches();
        if let Some(protected) = rewrites.iter().find(|target| shared.contains(*target)) {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: format!(
                    "refusing to delete or rewrite {protected}: it is the repository's shared \
                     default or integration branch, which no broker operation may delete, \
                     force-update or rebase. Nothing was run."
                ),
            });
        }
        // Advancing a shared branch (merging into main) is ordinary; it is
        // only never attributed to a session that happens to record it.
        let targets: Vec<String> = rewrites
            .into_iter()
            .chain(
                advances
                    .into_iter()
                    .filter(|target| !shared.contains(target)),
            )
            .collect();
        let owners: Vec<crate::Session> = if targets.is_empty() {
            Vec::new()
        } else {
            self.store()
                .live_sessions()?
                .into_iter()
                .filter(|session| {
                    session.id != request.session_id
                        && !session.status.is_closed()
                        && targets.contains(&session.branch)
                })
                .collect()
        };
        match (owners.as_slice(), request.cross_session) {
            ([], None) => Ok(None),
            ([], Some(id)) => Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: format!(
                    "--cross-session {id} names no live session whose branch this command deletes or rewrites"
                ),
            }),
            ([owner], Some(id)) if owner.id == id => Ok(Some(id)),
            (owners, _) => {
                let owner = owners
                    .iter()
                    .find(|owner| Some(owner.id) != request.cross_session)
                    .unwrap_or(&owners[0]);
                Err(BrokerOpError::InvalidCoordinatedOperation {
                    reason: format!(
                        "refusing a destructive operation from session {}: branch {} belongs to live session {} ({:?}). \
                         Run it from session {}, or, with the operator's confirmation, add --cross-session {}",
                        request.session_id, owner.branch, owner.id, owner.task, owner.id, owner.id
                    ),
                })
            }
        }
    }

    /// Execute through the normal coordinated-operation state machine while
    /// allowing a caller to revalidate local state under the repository lock,
    /// then durably journal structured successful stdout before success.
    pub(crate) fn run_coordinated_operation_at_with_hooks<P, F>(
        &mut self,
        request: CoordinatedCommand,
        cwd: &Path,
        queue_wait: QueueWait,
        pre_execute: P,
        on_success: F,
    ) -> Result<CoordinatedOperationReport, BrokerOpError>
    where
        P: FnOnce() -> Result<(), String>,
        F: FnOnce(&CapturedOutput, i64) -> Result<Option<serde_json::Value>, String>,
    {
        self.run_coordinated_operation_observing(
            request,
            cwd,
            queue_wait,
            pre_execute,
            on_success,
            None,
            None,
            None,
        )
    }

    /// As [`Self::run_coordinated_operation_at_with_wait`] for `broker push`
    /// of a session branch.
    ///
    /// `tip_check` names the pushed destination ref and a check of the tip
    /// the push's own under-lock `ls-remote` saw there. The check runs under
    /// the push lock, after that read and before Git runs; an `Err` resolves
    /// the operation unstarted and is returned as the refusal reason, so a
    /// push decided against a remote tip never runs against another one.
    /// When `default_ref` is given, the same read also reads it, reported as
    /// [`CoordinatedOperationReport::remote_default_observation`]. No extra
    /// network call: the read the push makes anyway carries one more pattern.
    pub(crate) fn run_coordinated_session_push(
        &mut self,
        request: CoordinatedCommand,
        cwd: &Path,
        queue_wait: QueueWait,
        default_ref: Option<&str>,
        tip_check: RemoteTipCheck<'_>,
    ) -> Result<CoordinatedOperationReport, BrokerOpError> {
        self.run_coordinated_operation_observing(
            request,
            cwd,
            queue_wait,
            || Ok(()),
            |_, _| Ok(None),
            default_ref,
            Some(tip_check),
            None,
        )
    }

    /// Publish the pinned train bookmark with JJ while using the existing
    /// Git push lane, pre-push checks and remote-outcome reconciliation.
    pub(crate) fn run_coordinated_jj_bookmark_push(
        &mut self,
        request: CoordinatedCommand,
        cwd: &Path,
        operation: &str,
        bookmark: &str,
        head: &str,
        default: (&str, &str),
    ) -> Result<CoordinatedOperationReport, BrokerOpError> {
        let (default_ref, gated_base) = default;
        self.run_coordinated_operation_observing(
            request,
            cwd,
            QueueWait::Seconds(60),
            || Ok(()),
            |_, _| Ok(None),
            Some(default_ref),
            None,
            Some(JjTransport::BookmarkPush {
                operation,
                bookmark,
                head,
                gated_base,
            }),
        )
    }

    pub(crate) fn run_coordinated_jj_branch_fetch(
        &mut self,
        request: CoordinatedCommand,
        cwd: &Path,
        queue_wait: QueueWait,
        branch: &str,
    ) -> Result<CoordinatedOperationReport, BrokerOpError> {
        self.run_coordinated_operation_observing(
            request,
            cwd,
            queue_wait,
            || Ok(()),
            |_, _| Ok(None),
            None,
            None,
            Some(JjTransport::FetchBranch(branch)),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn run_coordinated_operation_observing<P, F>(
        &mut self,
        mut request: CoordinatedCommand,
        cwd: &Path,
        queue_wait: QueueWait,
        pre_execute: P,
        on_success: F,
        observe_default: Option<&str>,
        tip_check: Option<RemoteTipCheck<'_>>,
        jj_transport: Option<JjTransport<'_>>,
    ) -> Result<CoordinatedOperationReport, BrokerOpError>
    where
        P: FnOnce() -> Result<(), String>,
        F: FnOnce(&CapturedOutput, i64) -> Result<Option<serde_json::Value>, String>,
    {
        // Starts before any preparation, so what preparation spends is taken
        // out of what the lock may wait (#219).
        let admission = AdmissionDeadline::start(queue_wait);
        normalize_repeated_program_name(request.provider, &mut request.args);
        if request.provider == OperationProvider::Git {
            git_scopes::apply_fetch_defaults(&mut request.args);
        }
        if request.args.is_empty() {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: format!(
                    "broker {} requires arguments after --",
                    request.provider.as_str()
                ),
            });
        }
        if request.provider == OperationProvider::Git {
            refuse_code_executing_git_options(&request.args)?;
        }
        let push_stages = request.provider == OperationProvider::Git && is_push(&request.args);
        let prepare_span = push_stage_span(push_stages, "push_git_prepare");
        if request.provider == OperationProvider::Git
            && let Some(directory) = git_explicit_directory(&request.args, cwd)?
        {
            let selected = crate::GitRepo::discover(&directory)?;
            if selected.git_common_dir()? != self.repo_handle().git_common_dir()? {
                return Err(BrokerOpError::InvalidCoordinatedOperation {
                    reason: format!(
                        "git -C target {:?} is outside this broker repository; run the operation through that repository's broker",
                        directory
                    ),
                });
            }
        }
        let github_target = if request.provider == OperationProvider::Github {
            request
                .repository
                .as_deref()
                .map(|repository| crate::resolve_github_target(repository, &request.args))
                .transpose()?
        } else {
            None
        };
        let inferred = match request.provider {
            OperationProvider::Git => classify_git(&request.args),
            OperationProvider::Github => classify_gh(&request.args),
        };
        let (effect, classification) = resolve_effect(inferred, request.declared_effect)?;
        let mut admission = admission.bounded_for(
            effect,
            is_long_running_read(request.provider, &request.args),
            request.provider,
        );
        if effect == OperationEffect::Destructive && !request.destructive_confirmed {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: DESTRUCTIVE_FLAG_REQUIRED.into(),
            });
        }
        let mut authorization_reason =
            validate_authorization_reason(request.authorization_reason.as_deref())?;
        if effect != OperationEffect::Read && authorization_reason.is_none() {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: "coordinated writes require --reason identifying their authorization"
                    .into(),
            });
        }
        if request.provider == OperationProvider::Github && effect != OperationEffect::Read {
            validate_gh_file_arguments(&request.args, cwd)?;
        }
        // A session id is all a caller needs to name a session, so it proves
        // nothing about whose branch is being deleted or rewritten. Before
        // anything is journaled: the refusal leaves no operation behind (#393).
        if request.ref_write_acknowledged {
            authorization_reason =
                authorization_reason.map(|reason| format!("{reason} [ref-write-acknowledged]"));
        }
        let mut gh_targets = if request.provider == OperationProvider::Github {
            let (targets, bound_args) =
                self.check_gh_ref_write(&request, cwd, github_target.as_ref())?;
            if let Some(args) = bound_args {
                // The argv journaled and run is the one just checked.
                request.args = args;
            }
            targets
        } else {
            GhRefTargets::default()
        };
        // Branches this GitHub command deletes, rewrites or advances, kept
        // for the write-block check below.
        let gh_named: Vec<String> = gh_targets
            .rewrite
            .iter()
            .chain(&gh_targets.advance)
            .cloned()
            .collect();
        let acceptance_candidate = gh_targets.acceptance_candidate.take();
        if let Some(owner) = self.refuse_foreign_session_branches(&request, effect, gh_targets)? {
            // Recorded with the authorization, so the journal says which
            // session's branch this operation was allowed to touch.
            authorization_reason =
                authorization_reason.map(|reason| format!("{reason} [cross-session {owner}]"));
        }

        let git_operation =
            (request.provider == OperationProvider::Git).then(|| git_operation_kind(&request.args));
        let is_remote_git = git_operation == Some(GitOperationKind::Remote);
        let resolved_target = match (
            &request.resolved_target,
            &request.repository,
            request.provider,
        ) {
            (Some(expected), None, OperationProvider::Git) if is_remote_git => {
                let repo = crate::GitRepo::discover(cwd)?;
                let actual = repo.resolve_remote_command_target(
                    git_subcommand_args(&request.args).expect("remote Git command was parsed"),
                    None,
                )?;
                if actual.remote_name != expected.remote_name
                    || actual.coordination_key != expected.coordination_key
                {
                    return Err(BrokerOpError::InvalidCoordinatedOperation {
                        reason: format!(
                            "Git command resolved to {} via remote {:?}, but the internal workflow authorized {} via remote {:?}",
                            actual.coordination_key,
                            actual.remote_name,
                            expected.coordination_key,
                            expected.remote_name
                        ),
                    });
                }
                Some(actual)
            }
            (Some(_), _, _) => {
                return Err(BrokerOpError::InvalidCoordinatedOperation {
                    reason: "a resolved remote target is only valid for internal Git operations without a second repository assertion".into(),
                });
            }
            (None, Some(repository), OperationProvider::Git) if is_remote_git => {
                validate_repository(repository)?;
                let repo = crate::GitRepo::discover(cwd)?;
                Some(repo.resolve_remote_command_target(
                    git_subcommand_args(&request.args).expect("remote Git command was parsed"),
                    Some(repository),
                )?)
            }
            (None, Some(_), OperationProvider::Github) => {
                debug_assert!(github_target.is_some());
                None
            }
            (None, Some(repository), OperationProvider::Git) => {
                validate_repository(repository)?;
                None
            }
            (None, None, OperationProvider::Github) => {
                return Err(BrokerOpError::InvalidCoordinatedOperation {
                    reason: GH_REPO_REQUIRED.into(),
                });
            }
            (None, None, OperationProvider::Git) if is_remote_git => {
                return Err(BrokerOpError::InvalidCoordinatedOperation {
                    reason: REMOTE_GIT_REPO_REQUIRED.into(),
                });
            }
            (None, None, OperationProvider::Git) => None,
        };
        // Before anything is journaled, queued or sent, because that is the
        // whole value of the check: a refusal leaves no operation to reconcile
        // and no question about what reached GitHub (#184).
        if let Some(target) = &github_target
            && effect != OperationEffect::Read
        {
            refuse_undefined_labels(&request.args, &target.display_slug, cwd)?;
        }
        // One repository has exactly one coordination key. The head-of-line
        // check below matches `repository` exactly, so a second spelling is not
        // cosmetic: a wedged operation journaled as `owner/Name` would not block
        // a later push journaled as `github.com/owner/name`, and the check that
        // exists to fail closed would fail open instead (issue #166).
        let (repository, canonical_identity) =
            match (&resolved_target, &request.repository, request.provider) {
                (Some(target), _, OperationProvider::Git) => {
                    (target.coordination_key.clone(), true)
                }
                (None, Some(_), OperationProvider::Github) => (
                    github_target
                        .as_ref()
                        .expect("resolved GitHub target")
                        .coordination_key
                        .clone(),
                    true,
                ),
                // A local Git command selects no remote, so it cannot resolve its
                // own identity the way `push` does. Anchoring it to `origin` --
                // the same anchor gates already use -- gives `tag -a` and the
                // `push` that publishes that tag one key instead of two.
                (None, assertion, OperationProvider::Git) => {
                    match canonical_local_repository(cwd, assertion.as_deref())? {
                        Some(key) => (key, true),
                        None => (
                            assertion
                                .clone()
                                .unwrap_or_else(|| format!("local:{}", self.main_root().display())),
                            false,
                        ),
                    }
                }
                (Some(_), _, OperationProvider::Github) => unreachable!("validated above"),
                (None, None, OperationProvider::Github) => unreachable!("validated above"),
            };
        // Canonical identities must not be confused with derived host-resource
        // keys. Preserve existing records; reject before any new write journals.
        if request.provider == OperationProvider::Git
            && effect != OperationEffect::Read
            && resolved_target.is_some()
            && repository.contains("::git-ref/")
        {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: "the canonical remote identity contains a reserved coordination marker; use a remote path without that marker before retrying".into(),
            });
        }
        // Derived before anything queues, from the command line alone. A
        // recognized comment or review write coordinates per resource; every
        // other command stays repository-wide (#181).
        let resource_scope = if effect == OperationEffect::Read {
            None
        } else {
            resource_lock_scope(request.provider, &request.args)
        };
        if request
            .scope
            .as_deref()
            .is_some_and(|scope| scope.starts_with(git_scopes::SESSION_COMMIT_SCOPE_PREFIX))
        {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: format!(
                    "scope prefix {:?} is reserved for commits the broker proves are confined to their session branch",
                    git_scopes::SESSION_COMMIT_SCOPE_PREFIX
                ),
            });
        }
        if request
            .scope
            .as_deref()
            .is_some_and(|scope| scope.starts_with(git_scopes::SESSION_RESCUE_SCOPE_PREFIX))
        {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: format!(
                    "scope prefix {:?} is reserved for rescue pushes the broker proves are confined to their session's rescue ref",
                    git_scopes::SESSION_RESCUE_SCOPE_PREFIX
                ),
            });
        }
        // A push proven by its command line to write only this session's
        // rescue ref is recorded under the reserved scope derived here.
        let rescue_ref = (request.provider == OperationProvider::Git
            && effect == OperationEffect::Write)
            .then(|| git_scopes::rescue_push_ref(&request.args, request.session_id))
            .flatten();
        let main_root = self.main_root().to_path_buf();
        let session_hooks_hold_lock = request.provider == OperationProvider::Git
            && effect != OperationEffect::Read
            && session_hooks_hold_repository_lock_enabled(&main_root);
        // The caller's own live session, the only branch a session lane may
        // name. A missing or closed session keeps the repository lane.
        let own_session =
            if request.provider == OperationProvider::Git && effect != OperationEffect::Read {
                self.store()
                    .session(request.session_id)
                    .ok()
                    .filter(|session| !session.status.is_closed())
            } else {
                None
            };
        // A commit proven to run in the session's own linked worktree on the
        // session's own branch writes only that branch: it takes that branch's
        // lane, hooks included, unless the repository opted out. Anything
        // unproven (main checkout, detached or foreign HEAD, a declared scope)
        // keeps the repository-wide lane.
        let commit_lane = (request.provider == OperationProvider::Git
            && effect != OperationEffect::Read
            && git_scopes::is_plain_commit(&request.args))
        .then(|| match &own_session {
            None => Err(git_scopes::LANE_NO_LIVE_SESSION),
            Some(_) if session_hooks_hold_lock => Err(git_scopes::LANE_SESSION_HOOKS_HOLD_LOCK),
            Some(_) if request.scope.is_some() => Err(git_scopes::LANE_DECLARED_SCOPE),
            Some(session) => git_scopes::validate_session_commit(
                cwd,
                &main_root,
                Path::new(&session.worktree_path),
                &session.branch,
                admission,
                &repository,
            )
            .map_err(|error| git_scopes::lane_unavailable_code(&error)),
        });
        let session_commit_ref = commit_lane
            .as_ref()
            .and_then(|lane| lane.as_ref().ok())
            .cloned();
        // A strict push of the caller's own session branch is not widened by
        // the repository's `pre-push` hook unless the repository opted out.
        // The hooks still run inside the push exactly as before.
        let session_branch_hooks = !session_hooks_hold_lock
            && own_session.as_ref().is_some_and(|session| {
                git_scopes::strict_push_destination(&request.args).is_some_and(|destination| {
                    destination == format!("refs/heads/{}", session.branch)
                })
            });
        // A strict fetch or push spelling narrows only when this repository's
        // configuration proves its footprint. Otherwise it runs on the
        // repository-wide lane, as every such spelling did before, instead of
        // being refused; it is journaled `repository` so a recomputed scope
        // stays wide too. A configuration that changes while the operation
        // queues is still refused under the lane.
        let profile_unavailable = (request.provider == OperationProvider::Git
            && session_commit_ref.is_none()
            && resource_scope.is_some())
        .then(|| {
            git_scopes::validate_repository(
                cwd,
                &request.args,
                admission,
                &repository,
                session_branch_hooks,
            )
            .err()
            .map(|error| session_lane_reason(&error, session_hooks_hold_lock))
        })
        .flatten();
        let profile_unproven = profile_unavailable.is_some();
        let resource_scope = if profile_unproven {
            None
        } else {
            session_commit_ref
                .as_deref()
                .map(|branch_ref| format!("git-ref/{branch_ref}"))
                .or(resource_scope)
        };
        let lock_key = coordination_lock_key(&repository, resource_scope.as_deref());
        // Which lane this write asked for and, when it stays wide, why: a
        // lane that is never taken must say so instead of collapsing into
        // "wide" (the busiest repository ran on 0.8.85 with no session lane
        // ever taken and nothing recording the reason).
        let narrow_lane = narrow_lane_kind(request.provider, effect, &request.args).map(|kind| {
            NarrowLaneDecision {
                kind,
                unavailable: if resource_scope.is_some() {
                    None
                } else {
                    Some(
                        profile_unavailable
                            .or_else(|| {
                                commit_lane
                                    .as_ref()
                                    .and_then(|lane| lane.as_ref().err().copied())
                            })
                            .unwrap_or_else(|| {
                                if kind == "push" {
                                    wide_push_lane_reason(
                                        &main_root,
                                        cwd,
                                        &request.args,
                                        own_session.as_ref(),
                                    )
                                } else {
                                    git_scopes::LANE_NOT_STRICT_SPELLING
                                }
                            }),
                    )
                },
            }
        });
        if let Some(lane) = narrow_lane {
            crate::phase_telemetry::add(lane.phase(), Duration::ZERO);
        }
        let mut lanes = LaneTelemetry {
            narrow_lane,
            ..LaneTelemetry::default()
        };

        let scope_was_declared = request.scope.is_some();
        // The derived scope is also the audit scope, so the journal names the
        // resource the lock actually protects. A caller-declared scope still
        // wins for the record, but never changes which lock is taken.
        let scope = if profile_unproven {
            "repository".to_string()
        } else {
            request
                .scope
                .or_else(|| {
                    session_commit_ref
                        .as_deref()
                        .map(git_scopes::session_commit_record_scope)
                })
                .or_else(|| {
                    rescue_ref
                        .as_deref()
                        .map(git_scopes::session_rescue_record_scope)
                })
                .or_else(|| resource_scope.clone())
                .unwrap_or_else(|| "repository".into())
        };
        validate_scope(&scope)?;
        if inferred.is_none() && !scope_was_declared {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: "ambiguous operation requires an explicit --scope as well as --effect"
                    .into(),
            });
        }

        let is_remote_write = effect != OperationEffect::Read
            && (resolved_target.is_some() || github_target.is_some());
        // A fetch of one branch into its own tracking ref touches nothing but
        // that local ref and is safe to repeat, so no ending of it -- error,
        // timeout or crash -- leaves anything for an operator to inspect.
        let repeatable_fetch = request.provider == OperationProvider::Git
            && git_scopes::is_repeatable_tracking_fetch(&request.args);
        let remote_outcome_uncertain = is_remote_write && !repeatable_fetch;

        // Register before queueing, not after acquiring. An operation that only
        // existed once it held the lock was invisible for the whole wait, so a
        // caller could not tell a queued command from one that never started and
        // re-issued it (issue #138).
        let command_json = redacted_command(request.provider, &request.args)?;

        // What the push's hooks are told it is (#264). A delete-only push sends
        // nothing a pre-push gate could verify, so the broker runs no dry run
        // of its own for it; the repository's hook still runs, once, inside the
        // push, and can short-circuit on `AETHYME_PUSH_KIND=delete-only`.
        let push_shape = (request.provider == OperationProvider::Git)
            .then(|| classify_push(&request.args))
            .flatten();
        // A push runs the repository's pre-push hook (in the dry run below,
        // in the push itself, or both): its commands get a temp directory of
        // this session's, so what they leave under `$TMPDIR` goes with the
        // run. Held until both commands ended; dropping it ends the run.
        let command_temp = (effect != OperationEffect::Read
            && request.provider == OperationProvider::Git
            && is_push(&request.args))
        .then(|| self.command_temp_for_session(request.session_id))
        .flatten();
        let hooks_eligible = effect != OperationEffect::Read
            && request.provider == OperationProvider::Git
            && is_push(&request.args)
            && !push_sets_upstream(&request.args)
            && push_shape
                .as_ref()
                .is_none_or(|shape| shape.kind != PushKind::DeleteOnly);
        // A strict push of the caller's own session branch runs its hook
        // before every lock unless the repository said otherwise. Inside the
        // push, the hook held the shared repository lane for its whole run: a
        // repository-wide writer then waited for it while holding its
        // wide-intent lock, and every later session push queued behind both
        // (the busiest repository: 60 s refusals behind a 219 s hook). Inside
        // the push it also spent the push's 60 s deadline, and a slow hook
        // timed the transfer out as `outcome_unknown`.
        //
        // This holds on the repository-wide lane too: a repository whose
        // configuration cannot prove a narrow footprint still ran its hook
        // inside the push, under the lane, and every other push queued behind
        // it. The guard is the same on either lane: the hook runs against the
        // pinned SHAs, `matches_prechecked` re-reads every ref once the lanes
        // are held, and the transfer only runs `--no-verify` after that check.
        // Only the per-branch hook lane needs a narrow scope, because a wide
        // push has no branch key to serialise on.
        let session_push_hook_default = hooks_eligible
            && session_branch_hooks
            && git_scopes::pre_push_hook_installed(cwd, admission, &repository) == Some(true);
        // JJ does not run Git pre-push hooks. Run the exact Git dry-run
        // before taking the lane and compare its push plan again under lock.
        let hooks_ran_outside_lock = hooks_eligible
            && (matches!(&jj_transport, Some(JjTransport::BookmarkPush { .. }))
                || match hooks_outside_lock_setting(self.main_root()) {
                    Some(setting) => setting,
                    None => session_push_hook_default,
                });

        // Two identical commands from one session cannot both be intended: the
        // second would fire against state the first already changed. Now that a
        // queued operation is recorded, refusing the duplicate is possible before
        // it is queued rather than after both have run (issue #138).
        if effect != OperationEffect::Read
            && let Some(pending) = self
                .store()
                .unresolved_coordinated_operations(&repository)?
                .into_iter()
                .find(|pending| {
                    pending.session_id == request.session_id
                        && pending.command_json == command_json
                        && matches!(
                            pending.status,
                            OperationStatus::Prepared | OperationStatus::Running
                        )
                        && !process_is_gone(pending.pid)
                })
        {
            return Err(BrokerOpError::DuplicatePendingOperation {
                operation_id: pending.id,
                status: pending.status.as_str(),
                liveness: operation_liveness_summary(&pending),
            });
        }

        let operation = self
            .store()
            .create_coordinated_operation(&NewCoordinatedOperation {
                session_id: request.session_id,
                provider: request.provider,
                repository: repository.clone(),
                scope,
                effect,
                authorization_reason,
                command_json,
                pid: i64::from(std::process::id()),
                // Not known until the lock is held and the host guard begins.
                host_operation_id: None,
                identity_provenance: if canonical_identity {
                    OperationIdentityProvenance::VerifiedCanonical
                } else {
                    OperationIdentityProvenance::LocalRepository
                },
            })?;

        let queued_operation_id = operation.id;

        let ref_determination = measure_pr_merge_ref_determination(
            self.main_root(),
            cwd,
            &request.args,
            github_target.as_ref(),
        );

        // Run the push's local hooks before queueing for the lock, when the
        // repository opts in. A dry run executes `pre-push` against exactly the
        // commits the real push will send, so the expensive part happens outside
        // the lock and the fleet no longer serialises on the slowest gate
        // (issues #138, #146).
        let mut pinned_push_args = None;
        // Two pushes of one branch must not interleave between one's hook and
        // its transfer. A narrow push whose hook runs before the lanes holds
        // this branch-only lane from before the hook to the end: it is taken
        // first, while nothing else is held, so it cannot join a lock cycle.
        let mut _push_hook_lane = None;
        let prechecked_plan = if hooks_ran_outside_lock {
            // The hook gets its own generous budget: it holds no shared lane,
            // so a slow one delays only this push. The queue and transfer
            // deadline starts afresh once it has passed.
            let hook_deadline = match queue_wait {
                QueueWait::Forever => AdmissionDeadline::start_with_budget(None),
                QueueWait::Refuse | QueueWait::Seconds(_) => AdmissionDeadline::start_with_budget(
                    Some(pre_push_hook_budget(self.main_root())),
                ),
            };
            if session_push_hook_default {
                crate::phase_telemetry::add("push_hook_outside_lock_default", Duration::ZERO);
                if resource_scope.is_none() {
                    crate::phase_telemetry::add(
                        "push_hook_outside_lock_default_wide_lane",
                        Duration::ZERO,
                    );
                }
            }
            if resource_scope.is_some() {
                let _lane_span = push_stage_span(push_stages, "push_git_hook_lane_wait");
                let key = format!("{lock_key}::pre-push");
                match RepositoryWriteLock::acquire(
                    &main_root,
                    &key,
                    queued_operation_id,
                    Some(request.session_id),
                    || Ok("another push of this branch running its pre-push hook".to_string()),
                    hook_deadline.remaining_queue_wait(queue_wait),
                    |holder, elapsed| {
                        eprintln!(
                            "[coordination] waiting behind {holder} ({})",
                            humanize_duration(elapsed.as_secs())
                        )
                    },
                ) {
                    Ok(guard) => _push_hook_lane = Some(guard),
                    Err(error) => {
                        self.resolve_lane_refusal(
                            queued_operation_id,
                            "push_hook_lane_unavailable",
                            &key,
                            unidentified_lock_holder(),
                            None,
                            &lanes,
                        );
                        return Err(error);
                    }
                }
            }
            let _hook_span = push_stage_span(push_stages, "push_git_hook_dry_run");
            let plan = {
                let _read_span = push_stage_span(push_stages, "push_git_remote_read_before_lock");
                // Bounded: it now runs by default. A remote that does not
                // answer leaves the plan unavailable and refuses the push
                // before anything is queued or sent.
                crate::git::with_git_deadline(PRE_LANE_REMOTE_READ_BUDGET, || {
                    plan_exact_push(cwd, &request.args, resolved_target.as_ref())
                })
            };
            let pinned = match &plan {
                PushPlanning::Planned(exact) => pin_push_sources(&request.args, exact),
                _ => None,
            };
            let Some(pinned) = pinned else {
                self.resolve_unstarted_operation(
                    queued_operation_id,
                    "pre_push_sources_unavailable",
                );
                return Err(BrokerOpError::InvalidCoordinatedOperation {
                    reason: "cannot bind the pre-push hook to exact source objects; use an explicit remote and refspec".into(),
                });
            };
            let mut dry_run = crate::git::git_command();
            remove_inherited_git_config_overrides(&mut dry_run);
            let command_index =
                git_subcommand_index(&request.args).expect("push command was parsed");
            dry_run.args(&pinned[..command_index]);
            dry_run.arg("push").arg("--dry-run");
            dry_run.args(&pinned[command_index + 1..]);
            dry_run.current_dir(cwd);
            // The same environment the push's own hook run would see, short
            // of an operation id: the operation is not running yet, so a hook
            // cannot vouch for a protected-branch write from here.
            dry_run.env("AETHYME_BROKER_SESSION_ID", request.session_id.to_string());
            export_push_shape(&mut dry_run, push_shape.as_ref());
            if let Some(temp) = &command_temp {
                temp.apply(&mut dry_run);
            }
            match output_within(
                dry_run,
                hook_deadline,
                &repository,
                "running the pre-push dry run",
                None,
            ) {
                Ok(output) if output.status.success() => {}
                Ok(output) => {
                    // Failing here is the point: nothing is queued, and no other
                    // session waited on a gate that was going to refuse anyway.
                    let mut details = json!({ "reason": "pre_push_refused" });
                    add_failure_stderr_if_complete(
                        &mut details,
                        &output.stderr,
                        output.stderr_truncated,
                    );
                    if output.stdout_truncated || output.stderr_truncated {
                        details["output_truncated"] = json!({
                            "stdout": output.stdout_truncated,
                            "stderr": output.stderr_truncated,
                        });
                    }
                    self.resolve_unstarted_operation_with_details(queued_operation_id, details);
                    let safe_stderr = if output.stderr_truncated {
                        "provider stderr exceeded the broker capture limit; captured diagnostic is incomplete".into()
                    } else {
                        redacted_failure_stderr(&output.stderr)
                    };
                    return Err(BrokerOpError::InvalidCoordinatedOperation {
                        reason: format!(
                            "the repository's pre-push hook refused this push before the lock was taken: {}",
                            safe_stderr.trim()
                        ),
                    });
                }
                Err(error) => {
                    let reason = if matches!(&error, BrokerOpError::AdmissionTimedOut { .. }) {
                        "admission_timed_out"
                    } else {
                        "pre_push_unavailable"
                    };
                    self.resolve_unstarted_operation(queued_operation_id, reason);
                    return Err(error);
                }
            }
            pinned_push_args = Some(pinned);
            // The queue and transfer budget the caller asked for starts now.
            admission = AdmissionDeadline::start_with_budget(admission.budget);
            Some(plan)
        } else {
            None
        };

        drop(prepare_span);
        let lock_wait_span = push_stage_span(push_stages, "push_git_lock_wait");
        let lock_wait_started_at = (effect != OperationEffect::Read).then(unix_now_ms);
        let waiting_started_at = lock_wait_started_at.unwrap_or_else(unix_now_ms);
        let enqueued_at = operation.created_at;
        // Writer preference. flock grants no queue, so a repository-wide
        // writer polling for an exclusive lane could wait forever while narrow
        // writers keep re-taking it shared. Every writer that touches a
        // shareable lane first passes the matching wide-intent lock: a wide
        // writer holds it exclusively until it holds its lanes, and a narrow
        // writer takes it shared and releases it at once, so no new narrow
        // writer starts while a wide one waits. Order: intent (common, then
        // repository) -> common -> destination -> repository -> lane. A narrow
        // writer holds no lock while it waits for an intent, and flock releases
        // with the process, so a crash cannot leak or deadlock it.
        let wide_writer = resource_scope.is_none();
        let wide_intent_keys = if effect == OperationEffect::Read {
            Vec::new()
        } else {
            let mut keys = Vec::new();
            if request.provider == OperationProvider::Git {
                keys.push(wide_intent_key(&git_scopes::common_lock_key(cwd)?));
            }
            // Narrow GitHub writers share no repository lane; only Git narrow
            // writers and wide writers meet on it.
            if request.provider == OperationProvider::Git || wide_writer {
                keys.push(wide_intent_key(&repository));
            }
            keys
        };
        let wide_intent_started = std::time::Instant::now();
        let mut wide_intent_guards = Vec::new();
        for key in &wide_intent_keys {
            match RepositoryWriteLock::acquire_mode(
                &main_root,
                key,
                (queued_operation_id, Some(request.session_id)),
                || Ok("a repository-wide write waiting for, or taking, its lanes".to_string()),
                admission.remaining_queue_wait(queue_wait),
                OPERATION_LOCK_PROGRESS_INTERVAL,
                |holder, elapsed| {
                    eprintln!(
                        "[coordination] waiting behind {holder} ({})",
                        humanize_duration(elapsed.as_secs())
                    )
                },
                !wide_writer,
            ) {
                // A narrow writer only needed to pass the intent.
                Ok(guard) if wide_writer => wide_intent_guards.push(guard),
                Ok(_) => {}
                Err(error) => {
                    lanes.wide_intent_wait_ms =
                        Some(wide_intent_started.elapsed().as_millis() as i64);
                    self.resolve_lane_refusal(
                        queued_operation_id,
                        "wide_intent_unavailable",
                        key,
                        unidentified_lock_holder(),
                        lock_wait_started_at,
                        &lanes,
                    );
                    return Err(error);
                }
            }
        }
        let wide_intent_wait_ms = (!wide_intent_keys.is_empty())
            .then(|| wide_intent_started.elapsed().as_millis() as i64);
        lanes.wide_intent_wait_ms = wide_intent_wait_ms;
        if !wide_intent_keys.is_empty() {
            crate::phase_telemetry::add(
                "coordinated_wide_intent_wait",
                wide_intent_started.elapsed(),
            );
        }
        // Keep the historical exclusive lane as the parent of every narrow
        // Git lane. Holding it shared preserves exclusion with old clients and
        // unknown commands instead of silently fragmenting the lock protocol.
        // Local ref footprint is keyed by the common Git directory, not a
        // selected remote: origin and upstream can share the same local refs.
        // Always acquire this before the historical remote lane.
        let _git_common_guard = if effect != OperationEffect::Read
            && request.provider == OperationProvider::Git
        {
            let common_key = git_scopes::common_lock_key(cwd)?;
            let main_root = self.main_root().to_path_buf();
            match RepositoryWriteLock::acquire_mode(
                &main_root,
                &common_key,
                (queued_operation_id, Some(request.session_id)),
                || {
                    let holder = lock_holder_info_for_domain(
                        self.store(),
                        &repository,
                        None,
                        resource_scope.is_some(),
                        Some(OperationProvider::Git),
                    );
                    self.describe_prepared_operation_wait(
                        queued_operation_id,
                        holder,
                        &common_key,
                        enqueued_at,
                        waiting_started_at,
                    )
                },
                admission.remaining_queue_wait(queue_wait),
                OPERATION_LOCK_PROGRESS_INTERVAL,
                |holder, elapsed| {
                    eprintln!(
                        "[coordination] waiting for local Git common-directory lane: {holder} ({})",
                        humanize_duration(elapsed.as_secs())
                    )
                },
                resource_scope.is_some(),
            ) {
                Ok(guard) => {
                    lanes.git_common_lane_wait_ms = Some(guard.queue_wait_ms);
                    Some(guard)
                }
                Err(error) => {
                    let holder = lock_holder_info_for_domain(
                        self.store(),
                        &repository,
                        None,
                        resource_scope.is_some(),
                        Some(OperationProvider::Git),
                    );
                    self.resolve_lane_refusal(
                        queued_operation_id,
                        "local_git_lane_unavailable",
                        &common_key,
                        holder,
                        lock_wait_started_at,
                        &lanes,
                    );
                    return Err(error);
                }
            }
        } else {
            None
        };
        let _git_destination_guard =
            if let Some(destination_ref) = git_scopes::local_destination_ref(&request.args) {
                let key = format!("{}::{}", git_scopes::common_lock_key(cwd)?, destination_ref);
                let main_root = self.main_root().to_path_buf();
                match RepositoryWriteLock::acquire(
                    &main_root,
                    &key,
                    queued_operation_id,
                    Some(request.session_id),
                    || {
                        // Aliases share this local ref; a same-remote operation
                        // does not prove who owns its destination lock.
                        let holder = unidentified_lock_holder();
                        self.describe_prepared_operation_wait(
                            queued_operation_id,
                            holder,
                            &key,
                            enqueued_at,
                            waiting_started_at,
                        )
                    },
                    admission.remaining_queue_wait(queue_wait),
                    |holder, elapsed| {
                        eprintln!(
                            "[coordination] waiting for {key}: {holder} ({})",
                            humanize_duration(elapsed.as_secs())
                        )
                    },
                ) {
                    Ok(guard) => {
                        lanes.local_ref_lane_wait_ms = Some(guard.queue_wait_ms);
                        Some(guard)
                    }
                    Err(error) => {
                        self.resolve_lane_refusal(
                            queued_operation_id,
                            "local_ref_lane_unavailable",
                            &key,
                            unidentified_lock_holder(),
                            lock_wait_started_at,
                            &lanes,
                        );
                        return Err(error);
                    }
                }
            } else {
                None
            };
        let _git_repository_guard = if effect != OperationEffect::Read
            && request.provider == OperationProvider::Git
            && resource_scope.is_some()
        {
            let main_root = self.main_root().to_path_buf();
            match RepositoryWriteLock::acquire_shared(
                &main_root,
                &repository,
                (queued_operation_id, Some(request.session_id)),
                || {
                    let holder = lock_holder_info_for_scope(self.store(), &repository, None, true);
                    self.describe_prepared_operation_wait(
                        queued_operation_id,
                        holder,
                        &repository,
                        enqueued_at,
                        waiting_started_at,
                    )
                },
                admission.remaining_queue_wait(queue_wait),
                |holder, elapsed| {
                    eprintln!(
                        "[coordination] waiting for Git repository compatibility lane: {holder} ({}); local broker commit may proceed in its own session",
                        humanize_duration(elapsed.as_secs())
                    )
                },
            ) {
                Ok(guard) => {
                    lanes.repository_lane_wait_ms = Some(guard.queue_wait_ms);
                    Some(guard)
                }
                Err(error) => {
                    let holder = lock_holder_info_for_scope(self.store(), &repository, None, true);
                    self.resolve_lane_refusal(
                        queued_operation_id,
                        "repository_lane_unavailable",
                        &repository,
                        holder,
                        lock_wait_started_at,
                        &lanes,
                    );
                    return Err(error);
                }
            }
        } else {
            None
        };
        let lock = if effect == OperationEffect::Read {
            None
        } else {
            let main_root = self.main_root().to_path_buf();
            if let Err(error) = admission.check(&repository, "preparing the operation") {
                self.resolve_unstarted_operation(queued_operation_id, "admission_timed_out");
                return Err(error);
            }
            match RepositoryWriteLock::acquire(
                &main_root,
                &lock_key,
                queued_operation_id,
                Some(request.session_id),
                || {
                    let holder = lock_holder_info_for_scope(
                        self.store(),
                        &repository,
                        resource_scope.as_deref(),
                        false,
                    );
                    self.describe_prepared_operation_wait(
                        queued_operation_id,
                        holder,
                        &lock_key,
                        enqueued_at,
                        waiting_started_at,
                    )
                },
                admission.remaining_queue_wait(queue_wait),
                |holder, elapsed| {
                    eprintln!(
                        "[coordination] still waiting for the {lock_key} write lock: {holder} (waited {})",
                        humanize_duration(elapsed.as_secs())
                    );
                },
            ) {
                Ok(lock) => Some(lock),
                Err(error) => {
                    // Nothing ran, so the record must not linger as queued.
                    let holder = lock_holder_info_for_scope(
                        self.store(),
                        &repository,
                        resource_scope.as_deref(),
                        false,
                    );
                    self.resolve_lane_refusal(
                        queued_operation_id,
                        "lock_unavailable",
                        &lock_key,
                        holder,
                        lock_wait_started_at,
                        &lanes,
                    );
                    return Err(error);
                }
            }
        };
        // Every lane is held: later narrow writers may queue behind them again.
        drop(wide_intent_guards);
        drop(lock_wait_span);
        let locked_checks_span = push_stage_span(push_stages, "push_git_locked_checks");
        if request.provider == OperationProvider::Git && resource_scope.is_some() {
            // Re-prove the footprint under the lane: a session commit's HEAD
            // or a push's configuration may have changed while it queued.
            let checked = match (&session_commit_ref, &own_session) {
                (Some(branch_ref), Some(session)) => git_scopes::validate_session_commit(
                    cwd,
                    &main_root,
                    Path::new(&session.worktree_path),
                    &session.branch,
                    admission,
                    &repository,
                )
                .and_then(|proven| {
                    if proven == *branch_ref {
                        Ok(())
                    } else {
                        Err(BrokerOpError::InvalidCoordinatedOperation {
                            reason: "the session worktree changed branch while the commit queued"
                                .into(),
                        })
                    }
                }),
                _ => git_scopes::validate_repository(
                    cwd,
                    &request.args,
                    admission,
                    &repository,
                    session_branch_hooks,
                ),
            };
            if let Err(error) = checked {
                self.resolve_unstarted_operation(
                    queued_operation_id,
                    "resource_profile_unavailable",
                );
                return Err(error);
            }
        }
        if effect != OperationEffect::Read {
            // Before the write block is evaluated: an earlier operation whose
            // child finished but whose record stayed pending on a busy
            // database is settled from its journal here, so a journaled
            // success never blocks this write. The earlier holder wrote its
            // journal while it still held this lock, so it is on disk by now
            // even if this broker's open-time replay ran too early to see it.
            // Rows with no journal are untouched (outcome_journal invariant 3).
            crate::warn_unrecorded(
                "replay pending coordinated operation outcomes",
                self.replay_operation_outcome_journals("write_block_check"),
            );
            let unresolved = if request.provider == OperationProvider::Git {
                // Every Git operation in this broker executes in a worktree of
                // the same common directory. Unknown broad writes on another
                // remote therefore still fence local ref uncertainty.
                self.store()
                    .pending_coordinated_operations()?
                    .into_iter()
                    .filter(|operation| {
                        operation.provider == OperationProvider::Git
                            || operation.repository == repository
                    })
                    .collect::<Vec<_>>()
            } else {
                self.store()
                    .unresolved_coordinated_operations(&repository)?
            };
            for operation in unresolved {
                // Two operations block each other only where they would have
                // serialised. An unknown-outcome comment write leaves no ref
                // ambiguous, so it must not write-block a push -- and a stalled
                // push says nothing about a comment thread (#181).
                let recorded_scope = stored_resource_scope(&operation);
                if request.provider == OperationProvider::Git
                    && operation.provider == OperationProvider::Git
                    && recorded_scope.is_some()
                    && resource_scope.is_some()
                    && operation.repository != repository
                {
                    let recorded: Option<Vec<String>> =
                        serde_json::from_str(&operation.command_json).ok();
                    let recorded_destination = recorded
                        .as_ref()
                        .and_then(|args| args.get(1..))
                        .and_then(git_scopes::local_destination_ref);
                    let requested_destination = git_scopes::local_destination_ref(&request.args);
                    if !matches!((recorded_destination, requested_destination), (Some(left), Some(right))
                        if left == right)
                    {
                        continue;
                    }
                }
                if !git_scopes::scopes_conflict(
                    request.provider,
                    recorded_scope.as_deref(),
                    resource_scope.as_deref(),
                ) {
                    continue;
                }
                // A session's rescue ref is written only by that session's
                // rescue push, so an ambiguous rescue leaves only that ref in
                // doubt: it blocks that session's writes and any write naming
                // the ref, never another session's.
                if operation.session_id != request.session_id
                    && matches!(
                        operation.status,
                        OperationStatus::Running | OperationStatus::OutcomeUnknown
                    )
                    && let Some(rescue_ref) = own_rescue_ref(&operation)
                    && !request_may_touch_rescue_ref(
                        request.provider,
                        &request.args,
                        &gh_named,
                        &rescue_ref,
                    )
                {
                    crate::phase_telemetry::add(
                        "unknown_session_rescue_write_not_blocking",
                        Duration::ZERO,
                    );
                    continue;
                }
                // A session's own branch is written only by that session's
                // lanes, so an ambiguous write there leaves only that branch
                // in doubt. It blocks that session's writes and every write on
                // that branch's lane; another session's writes elsewhere,
                // repository-wide and GitHub ones included, go ahead. An
                // ambiguous write anywhere else still blocks everything.
                if operation.session_id != request.session_id
                    && matches!(
                        operation.status,
                        OperationStatus::Running | OperationStatus::OutcomeUnknown
                    )
                    && let Some(branch_scope) = own_session_branch_scope(self, &operation)
                    && resource_scope.as_deref() != Some(branch_scope.as_str())
                    && !request_names_branch(
                        request.provider,
                        &request.args,
                        &gh_named,
                        branch_scope.trim_start_matches("git-ref/refs/heads/"),
                    )
                {
                    crate::phase_telemetry::add(
                        "unknown_session_branch_write_not_blocking",
                        Duration::ZERO,
                    );
                    continue;
                }
                // A row whose run left a journal with a definite outcome is
                // decided even when the replay above could not write it yet
                // (its owner may still be retrying after releasing its
                // locks): never mark it unknown or block on it.
                if matches!(
                    operation.status,
                    OperationStatus::Running | OperationStatus::OutcomeUnknown
                ) && self.has_decided_outcome_journal(&operation)
                {
                    continue;
                }
                match operation.status {
                    // A prepared record now also covers an operation queued for
                    // this lock, so only a record whose owner is gone is abandoned.
                    // Resolving a live one would fail an operation that is merely
                    // waiting its turn (issue #138).
                    OperationStatus::Prepared if process_is_gone(operation.pid) => {
                        self.store().transition_coordinated_operation(
                            operation.id,
                            OperationStatus::Failed,
                            None,
                            Some(r#"{"reason":"abandoned_before_start"}"#),
                        )?;
                    }
                    OperationStatus::Prepared => {}
                    OperationStatus::Running => {
                        let blocking = self.store().transition_coordinated_operation(
                            operation.id,
                            OperationStatus::OutcomeUnknown,
                            operation.exit_code,
                            Some(r#"{"reason":"process_ended_without_outcome"}"#),
                        )?;
                        if git_scopes::try_reconcile(self, &blocking, cwd, admission)?
                            || try_reconcile_session_push(self, &blocking, admission)?
                            || self.auto_resolve_repeatable_fetch(&blocking, admission.at)
                        {
                            continue;
                        }
                        self.resolve_unstarted_operation(queued_operation_id, "repository_blocked");
                        return Err(BrokerOpError::CoordinatedOperationBlocked {
                            repository,
                            operation_id: blocking.id,
                            recovery: UnknownOutcomeRecovery::from_operation(&blocking),
                        });
                    }
                    OperationStatus::OutcomeUnknown => {
                        if git_scopes::try_reconcile(self, &operation, cwd, admission)?
                            || try_reconcile_session_push(self, &operation, admission)?
                            || self.auto_resolve_repeatable_fetch(&operation, admission.at)
                        {
                            continue;
                        }
                        let recovery = UnknownOutcomeRecovery::from_operation(&operation);
                        self.resolve_unstarted_operation(queued_operation_id, "repository_blocked");
                        return Err(BrokerOpError::CoordinatedOperationBlocked {
                            repository,
                            operation_id: operation.id,
                            recovery,
                        });
                    }
                    _ => {}
                }
            }
        }
        let mut fetch_journal = if request.provider == OperationProvider::Git {
            match git_scopes::FetchJournal::prepare(
                queued_operation_id,
                cwd,
                &request.args,
                admission,
                &repository,
            ) {
                Ok(journal) => journal,
                Err(error) => {
                    self.resolve_unstarted_operation(
                        queued_operation_id,
                        "fetch_evidence_unavailable",
                    );
                    return Err(error);
                }
            }
        } else {
            None
        };
        let mut host_guard = if is_remote_write {
            match crate::HostOperationGuard::begin_with_deadline(
                &self.host_operation_database_path()?,
                &lock_key,
                request.provider,
                effect,
                admission.at,
            ) {
                Ok(guard) => Some(guard),
                Err(error) => {
                    self.resolve_unstarted_operation(queued_operation_id, "host_lane_unavailable");
                    return Err(error.into());
                }
            }
        } else {
            None
        };
        if let Err(reason) = pre_execute() {
            self.resolve_unstarted_operation(queued_operation_id, "revalidation_failed");
            return Err(BrokerOpError::InvalidCoordinatedOperation { reason });
        }
        drop(locked_checks_span);
        let mut remote_default_observation = None;
        let push_planning = if request.provider == OperationProvider::Git {
            let _read_span = push_stage_span(push_stages, "push_git_remote_read_under_lock");
            plan_exact_push_observing(
                cwd,
                &request.args,
                resolved_target.as_ref(),
                observe_default,
                &mut remote_default_observation,
            )
        } else {
            PushPlanning::NotApplicable
        };
        let jj_command = if let Some(transport) = jj_transport {
            let checked = (|| -> Result<Command, String> {
                let target = resolved_target
                    .as_ref()
                    .ok_or("cannot prove the exact JJ remote")?;
                let checkout = crate::GitRepo::discover(cwd).map_err(|error| error.to_string())?;
                let current = checkout
                    .resolve_remote_target(&target.remote_name, None)
                    .map_err(|error| error.to_string())?;
                if current.fetch_url != target.fetch_url || current.push_url != target.push_url {
                    return Err("the JJ operation remote changed while it was queued".into());
                }
                let git = crate::git::git_command();
                let program = git
                    .get_program()
                    .to_str()
                    .ok_or("the verified Git executable path is not UTF-8")?;
                let git_config = format!("git.executable-path={}", json!(program));
                let mut command = Command::new("jj");
                command.args(["--config", &git_config]);
                match transport {
                    JjTransport::FetchBranch(branch) => {
                        let refspec = format!(
                            "refs/heads/{branch}:refs/remotes/{}/{branch}",
                            target.remote_name
                        );
                        if !repeatable_fetch || request.args.last() != Some(&refspec) {
                            return Err(
                                "cannot prove the single branch selected for JJ fetch".into()
                            );
                        }
                        let branch = format!("exact:{branch}");
                        command.args([
                            "--ignore-working-copy",
                            "git",
                            "fetch",
                            "--remote",
                            &target.remote_name,
                            "--branch",
                            &branch,
                        ]);
                    }
                    JjTransport::BookmarkPush {
                        operation,
                        bookmark,
                        head,
                        gated_base,
                    } => {
                        let Some(observed) = &remote_default_observation else {
                            return Err(
                                "cannot verify the train base on the remote default branch".into(),
                            );
                        };
                        if observed.oid.as_deref() != Some(gated_base) {
                            let tip = observed.oid.as_deref().unwrap_or("a missing ref");
                            return Err(format!(
                                "train gates used {gated_base}, but {} now reports {tip}; retry broker train against the current default branch",
                                observed.remote_ref
                            ));
                        }
                        if prechecked_plan.is_none() {
                            return Err("the train push was not verified by a Git dry run".into());
                        }
                        let PushPlanning::Planned(plan) = &push_planning else {
                            return Err("cannot prove the exact remote train push".into());
                        };
                        let destination = format!("refs/heads/{bookmark}");
                        if !matches!(
                            plan.destinations.as_slice(),
                            [update] if update.destination_ref == destination
                                && update.pre_push_sha.is_none() && update.proposed_sha == head
                        ) || plan.remote != target.remote_name
                        {
                            return Err(
                                "train push must create one new remote bookmark at the gated commit".into(),
                            );
                        }
                        let bookmark = format!("exact:{bookmark}");
                        command.args([
                            "--at-operation",
                            operation,
                            "git",
                            "push",
                            "--remote",
                            &target.remote_name,
                            "--bookmark",
                            &bookmark,
                        ]);
                    }
                }
                Ok(command)
            })();
            match checked {
                Ok(command) => Some(command),
                Err(reason) => {
                    self.resolve_unstarted_operation(
                        queued_operation_id,
                        "jj_remote_revalidation_failed",
                    );
                    return Err(BrokerOpError::InvalidCoordinatedOperation { reason });
                }
            }
        } else {
            None
        };
        // The counterpart for GitHub: what a create would produce, and the
        // number the repository already stands at. Taken here and not earlier
        // so the watermark is as close to the spawn as the lock allows --
        // every number assigned after it is a candidate for "this run did
        // that" (#184).
        let mut create_planning =
            if request.provider == OperationProvider::Github && effect != OperationEffect::Read {
                plan_github_create(&request.args, cwd)
            } else {
                CreatePlanning::NotApplicable
            };
        if let Some(target) = &github_target
            && let Err(error) =
                observe_create_watermark(&mut create_planning, &target.display_slug, cwd, admission)
        {
            self.resolve_unstarted_operation(queued_operation_id, "create_observation_failed");
            return Err(error);
        }

        // The hook verified specific commits. If any local ref moved while this
        // operation waited for the lock, that verification no longer describes
        // what would be sent, and the push must not proceed with hooks skipped.
        if let Some(prechecked) = &prechecked_plan
            && !push_planning.matches_prechecked(prechecked)
        {
            self.resolve_unstarted_operation(queued_operation_id, "refs_moved_after_pre_push");
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: "a local ref moved between the pre-push hook and acquiring the lock, so \
                         the hook no longer describes what would be pushed; re-run the command"
                    .into(),
            });
        }

        // A caller that chose how to push against a remote tip re-checks that
        // choice against the tip this read saw, under the lock the push holds,
        // so no brokered write can move the branch between check and push.
        if let Some((destination_ref, check)) = tip_check
            && let PushPlanning::Planned(plan) = &push_planning
            && let Some(destination) = plan
                .destinations
                .iter()
                .find(|destination| destination.destination_ref == destination_ref)
            && let Err(reason) = check(destination.pre_push_sha.as_deref())
        {
            self.resolve_unstarted_operation_with_details(
                queued_operation_id,
                json!({
                    "reason": "remote_tip_revalidation_failed",
                    "destination_ref": destination_ref,
                    "observed_sha": destination.pre_push_sha,
                }),
            );
            return Err(BrokerOpError::InvalidCoordinatedOperation { reason });
        }

        if let Some((number, expected)) = acceptance_candidate {
            let _phase = crate::phase_telemetry::span("pr_merge_acceptance_revalidate");
            let current = verify_github_origin(cwd, github_target.as_ref())
                .and_then(|target| gh_pr_refs(&number, cwd, target));
            if current.as_ref() != Ok(&expected) {
                self.resolve_unstarted_operation(
                    queued_operation_id,
                    "merge_candidate_unconfirmed",
                );
                crate::phase_telemetry::add(
                    "pr_merge_acceptance_candidate_unconfirmed",
                    Duration::ZERO,
                );
                return Err(BrokerOpError::InvalidCoordinatedOperation {
                    reason: format!(
                        "PR #{number} changed or could not be verified after waiting for the merge lane; obtain current evidence and retry"
                    ),
                });
            }
        }
        // A bounded request may spend its entire budget in revalidation or
        // push planning. It has not started the provider command in this
        // case, so leave the prepared journal row failed rather than claiming
        // that a remote write has an unknown outcome.
        if let Err(error) = admission.check(&repository, "preparing the operation") {
            self.resolve_unstarted_operation(queued_operation_id, "admission_timed_out");
            return Err(error);
        }

        if let Some(host_operation_id) = host_guard
            .as_ref()
            .map(|guard| guard.operation().operation_id.clone())
        {
            self.store()
                .attach_host_operation(operation.id, &host_operation_id)?;
        }
        if let Some(guard) = &mut host_guard {
            guard.mark_running()?;
        }
        let operation_db_path = crate::broker_db_path(self.main_root())?;
        let mut operation_heartbeat = OperationHeartbeat::start(
            &operation_db_path,
            operation.id,
            "executing coordinated operation",
        );
        let mut running_details = journal_details(
            classification,
            resolved_target.as_ref(),
            github_target.as_ref(),
            with_push_planning(json!({}), &push_planning),
        );
        if jj_command.is_some() {
            running_details["transport"] = json!("jj");
        }
        if let Some(heartbeat) = operation_heartbeat.as_ref() {
            add_operation_liveness(&mut running_details, heartbeat.liveness(unix_now_ms()));
        }
        if let Some(journal) = &fetch_journal {
            running_details["fetch_reconciliation"] = serde_json::to_value(journal)
                .expect("fetch journal contains only serializable fields");
        }
        // The run nonce binds this run's outcome journal to this row alone.
        let (_, run_nonce) = self
            .store()
            .start_coordinated_operation_run(operation.id, &running_details.to_string())?;

        // This is the spawn that performs the remote mutation, so the binary
        // it names is the whole point -- see `provider_command`.
        let native_jj = jj_command.is_some();
        let executable = if native_jj {
            "jj"
        } else {
            provider_executable(request.provider)
        };
        let mut command = if let Some(command) = jj_command {
            command
        } else {
            let mut command = provider_command(request.provider);
            let mut provider_args = pinned_push_args.unwrap_or_else(|| request.args.clone());
            // The hook already ran against these exact commits in the dry
            // run, and the plan was re-proven unchanged under the lock.
            if hooks_ran_outside_lock {
                let after_subcommand = git_subcommand_index(&provider_args)
                    .map_or(provider_args.len(), |index| index + 1);
                provider_args.insert(after_subcommand, "--no-verify".into());
            }
            command.args(&provider_args);
            command
        };
        if request.provider == OperationProvider::Git {
            export_push_shape(&mut command, push_shape.as_ref());
        }
        if let Some(temp) = &command_temp {
            temp.apply(&mut command);
        }
        // Trace2 gives us process-level evidence for the one useful
        // pre-transfer distinction Git itself does not expose in its exit
        // status: a local pre-push hook can reject the command before any
        // transport child starts. Keep the trace private and use it only for
        // the journal; it must not alter the command's user-facing output.
        let git_trace = (!native_jj
            && request.provider == OperationProvider::Git
            && is_remote_git
            && effect != OperationEffect::Read)
            .then(|| tempfile::NamedTempFile::new().ok())
            .flatten();
        if let Some(trace) = &git_trace {
            command.env("GIT_TRACE2_EVENT", trace.path());
        }
        // gh's child gets its own command-scope git config from
        // `github_command`; stripping it here would undo those overrides.
        if request.provider == OperationProvider::Git {
            remove_inherited_git_config_overrides(&mut command);
        }
        command
            .current_dir(cwd)
            .stdin(Stdio::inherit())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("AETHYME_BROKER_SESSION_ID", request.session_id.to_string());
        // The pre-push hook treats the operation id as coordination for
        // protected branches, so a read never carries one.
        if effect != OperationEffect::Read {
            command.env("AETHYME_BROKER_OPERATION_ID", operation.id.to_string());
        }
        if let Some(heartbeat) = operation_heartbeat.as_ref() {
            command.env(BROKER_OPERATION_PROGRESS_ENV, heartbeat.path());
        }
        if request.provider == OperationProvider::Github {
            command.env(
                "GH_REPO",
                &github_target
                    .as_ref()
                    .expect("resolved GitHub target")
                    .display_slug,
            );
        }
        // Split the budget a read spent by phase, so a timeout says whether
        // the broker or the provider used it (#555).
        let preparation_ms = admission.elapsed_ms();
        // A push that holds its lanes gets the whole process budget it asked
        // for. The queue wait spent part of `admission`; charging the git
        // process (its hook and its transfer) with what the lock wait left
        // killed pushes mid-hook right after a long wait. Refusing a push
        // whose queue wait ran out stays in the `admission.check` above.
        let process_deadline = if push_stages {
            crate::phase_telemetry::add("push_process_budget_restarted", Duration::ZERO);
            AdmissionDeadline::start_with_budget(admission.budget)
        } else {
            admission
        };
        // `provider_wait_ms` is measured on the deadline that bounded the
        // process: from its own start for a restarted one, after preparation
        // for the shared one.
        let provider_wait_baseline_ms = if push_stages { 0 } else { preparation_ms };
        let process_span = push_stage_span(push_stages, "push_git_process");
        let process_started = std::time::Instant::now();
        let provider_output = {
            let records_fetch = fetch_journal.is_some();
            // A Git write records who carries it out, so a later writer that
            // settles its unknown outcome can prove that process and its
            // group gone first (see `try_reconcile_session_push_inner`).
            let records_provider =
                request.provider == OperationProvider::Git && effect != OperationEffect::Read;
            let mut provider_recorded = false;
            let mut observe_provider = |observation: ProviderObservation| {
                if records_provider
                    && !provider_recorded
                    && let Some(identity) = &observation.identity
                {
                    provider_recorded = true;
                    let identity = serde_json::to_string(identity)
                        .expect("a process identity contains only serializable fields");
                    let update = self
                        .store()
                        .record_provider_process(operation.id, &identity);
                    crate::warn_unrecorded("persisting the provider process identity", update);
                }
                if let Some(journal) = &mut fetch_journal {
                    journal.observe(observation);
                    let serialized = serde_json::to_string(&*journal)
                        .expect("fetch journal contains only serializable fields");
                    let update = self
                        .store()
                        .record_fetch_observation(operation.id, &serialized);
                    crate::warn_unrecorded("persisting exact fetch provider evidence", update);
                }
            };
            output_within_observed(
                command,
                process_deadline,
                &repository,
                "executing coordinated operation",
                operation_heartbeat.as_ref(),
                MAX_COORDINATED_OUTPUT_BYTES,
                if records_fetch || records_provider {
                    Some(&mut observe_provider)
                } else {
                    None
                },
            )
        };
        drop(process_span);
        let process_elapsed = process_started.elapsed();
        // The hook has ended with the push: end its run now.
        self.finish_command_temp(request.session_id, command_temp);
        let _record_span = push_stage_span(push_stages, "push_git_record");
        let output = match provider_output {
            Ok(output) => output,
            Err(BrokerOpError::AdmissionTimedOut {
                repository,
                stage,
                budget,
            }) => {
                let operation_liveness =
                    operation_heartbeat.as_mut().map(OperationHeartbeat::finish);
                // A cut-off push whose destinations already hold what it
                // proposed has succeeded; recording it unknown would block
                // writes until an operator read the same remote by hand.
                let timeout_trace = git_trace
                    .as_ref()
                    .map(|trace| inspect_git_transfer_trace(trace.path()));
                // Killed while its own pre-push hook still ran, Git never
                // reached `push_refs`, the one place a ref update is sent.
                let killed_in_hook = remote_outcome_uncertain
                    && push_stages
                    && timeout_trace
                        .as_ref()
                        .is_some_and(GitTransferTrace::killed_in_pre_push_hook);
                let observed_push = (remote_outcome_uncertain
                    && request.provider == OperationProvider::Git)
                    .then(|| {
                        observe_timed_out_push(self.repo_handle(), &repository, &push_planning)
                    })
                    .flatten();
                let settled = settle_timed_out_push(
                    observed_push.as_ref().map(|(outcome, _)| *outcome),
                    killed_in_hook,
                );
                if remote_outcome_uncertain && request.provider == OperationProvider::Git {
                    crate::phase_telemetry::add(
                        match (observed_push.is_some(), settled) {
                            (_, Some(OperationStatus::Succeeded)) => {
                                "push_timeout_proven_succeeded"
                            }
                            (_, Some(_)) => "push_timeout_proven_not_sent",
                            (true, None) => "push_timeout_left_unknown",
                            (false, None) => "push_timeout_not_observed",
                        },
                        Duration::ZERO,
                    );
                }
                let proven_push = settled.and(observed_push).map(|(_, value)| value);
                let killed_in_hook = settled == Some(OperationStatus::Failed);
                let status = if settled == Some(OperationStatus::Succeeded) {
                    OperationStatus::Succeeded
                } else if killed_in_hook {
                    OperationStatus::Failed
                } else if remote_outcome_uncertain {
                    OperationStatus::OutcomeUnknown
                } else {
                    OperationStatus::Failed
                };
                if is_remote_write {
                    crate::phase_telemetry::add(
                        match status {
                            OperationStatus::OutcomeUnknown => {
                                "remote_write_outcome_unknown_timeout"
                            }
                            OperationStatus::Succeeded => "remote_write_succeeded_timeout",
                            _ if killed_in_hook => "remote_write_failed_timeout_in_pre_push_hook",
                            _ => "remote_write_failed_timeout",
                        },
                        Duration::ZERO,
                    );
                }
                let mut details = journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    with_push_planning(
                        json!({
                            "failure_class": "coordinated_operation_timeout",
                            "stage": stage,
                            "budget": budget,
                            "remote_outcome": if status == OperationStatus::Succeeded {
                                "succeeded"
                            } else if killed_in_hook {
                                "not_sent"
                            } else if remote_outcome_uncertain {
                                "unknown"
                            } else {
                                "not_applicable"
                            },
                            "preparation_ms": preparation_ms,
                            "provider_wait_ms": process_deadline.elapsed_ms().saturating_sub(provider_wait_baseline_ms),
                        }),
                        &push_planning,
                    ),
                );
                if native_jj {
                    details["transport"] = json!("jj");
                }
                if let Some(proof) = proven_push {
                    details["push_reconciliation"] = proof;
                }
                if push_stages && let Some(trace) = &timeout_trace {
                    let _span = crate::phase_telemetry::span("push_git_timeout_trace");
                    details["push_timeout_timing"] = push_timeout_timing(trace, process_elapsed);
                }
                if let Some(liveness) = operation_liveness {
                    add_operation_liveness(&mut details, liveness);
                }
                add_coordination_timing(
                    &mut details,
                    &lock_key,
                    lock_wait_started_at,
                    lock.as_ref(),
                    hooks_ran_outside_lock,
                    ref_determination,
                    &lanes,
                );
                let recorded = self.record_coordinated_outcome(
                    &operation,
                    &run_nonce,
                    status,
                    None,
                    &details.to_string(),
                    || Ok(()),
                )?;
                if let Some(pending) = &recorded.pending {
                    eprintln!("warning: {}", pending.message(status));
                }
                if let Some(conflict) = &recorded.conflict {
                    eprintln!("warning: {}", conflict.message());
                }
                let operation = recorded.operation;
                if should_invalidate_open_pr_listing(
                    request.provider,
                    &request.args,
                    operation.status,
                ) {
                    self.invalidate_cached_open_pr_listing();
                }
                if let Some(guard) = &mut host_guard {
                    guard.finish(operation.status)?;
                }
                if status == OperationStatus::OutcomeUnknown {
                    return Err(BrokerOpError::CoordinatedOperationBlocked {
                        repository,
                        operation_id: operation.id,
                        recovery: UnknownOutcomeRecovery::from_operation(&operation),
                    });
                }
                if effect == OperationEffect::Read {
                    return Err(BrokerOpError::ReadOperationTimedOut {
                        provider: provider_executable(request.provider),
                        operation_id: operation.id,
                        repository,
                        budget,
                        preparation_ms,
                        provider_wait_ms: process_deadline
                            .elapsed_ms()
                            .saturating_sub(provider_wait_baseline_ms),
                    });
                }
                if killed_in_hook && operation.status == OperationStatus::Failed {
                    return Err(BrokerOpError::PrePushHookTimedOut {
                        operation_id: operation.id,
                        repository,
                        budget,
                    });
                }
                return Err(BrokerOpError::CoordinatedOperationTimedOut {
                    provider: request.provider.as_str(),
                    operation_id: operation.id,
                    repository,
                    stage,
                    budget,
                });
            }
            Err(BrokerOpError::OperationIo { source, .. }) => {
                let operation_liveness =
                    operation_heartbeat.as_mut().map(OperationHeartbeat::finish);
                let mut details = journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    with_push_planning(
                        json!({
                            "reason": "spawn_failed",
                            "remote_contact": "not_contacted",
                            "remote_not_contacted": true,
                        }),
                        &push_planning,
                    ),
                );
                if native_jj {
                    details["transport"] = json!("jj");
                }
                if let Some(liveness) = operation_liveness {
                    add_operation_liveness(&mut details, liveness);
                }
                add_coordination_timing(
                    &mut details,
                    &lock_key,
                    lock_wait_started_at,
                    lock.as_ref(),
                    hooks_ran_outside_lock,
                    ref_determination,
                    &lanes,
                );
                let recorded = self.record_coordinated_outcome(
                    &operation,
                    &run_nonce,
                    OperationStatus::Failed,
                    None,
                    &details.to_string(),
                    || Ok(()),
                )?;
                if let Some(pending) = &recorded.pending {
                    eprintln!("warning: {}", pending.message(OperationStatus::Failed));
                }
                if let Some(conflict) = &recorded.conflict {
                    eprintln!("warning: {}", conflict.message());
                }
                let operation = recorded.operation;
                if let Some(guard) = &mut host_guard {
                    guard.finish(operation.status)?;
                }
                return Err(BrokerOpError::OperationSpawn {
                    executable: executable.into(),
                    source,
                });
            }
            Err(error) => {
                let _ = operation_heartbeat.as_mut().map(OperationHeartbeat::finish);
                return Err(error);
            }
        };
        // The heartbeat deliberately outlives the child. Everything below --
        // `on_success`, and the push and GitHub reconciles -- runs while the
        // row is still `running`, and one of those reconciles is an unbounded
        // `git ls-remote`. Stopping the heartbeat here left a healthy
        // operation looking `heartbeat_stale` after 30s, so every blocked
        // caller was told the holder may have died: the #138 failure this
        // machinery exists to prevent, restated more confidently.
        let transfer_trace = git_trace
            .as_ref()
            .map(|trace| inspect_git_transfer_trace(trace.path()));
        if push_stages && let Some(trace) = transfer_trace.as_ref() {
            // Counters, so a missing split reads as "no hook in this push" or
            // "the trace could not be split", never as a silent zero.
            if !trace.pre_push_hook {
                crate::phase_telemetry::add(
                    "push_git_trace_without_hook",
                    std::time::Duration::ZERO,
                );
            }
            match push_process_split(trace, process_elapsed) {
                Some(split) => {
                    for (name, elapsed) in split {
                        crate::phase_telemetry::add(name, elapsed);
                    }
                }
                None => crate::phase_telemetry::add(
                    "push_git_process_split_unavailable",
                    std::time::Duration::ZERO,
                ),
            }
        }
        let push_never_listed_remote_refs = push_provably_sent_no_update(
            &request.args,
            transfer_trace.as_ref(),
            cwd,
            resolved_target
                .as_ref()
                .map(|target| target.remote_name.as_str()),
        );
        let remote_contact = transfer_trace.and_then(GitTransferTrace::remote_contact);
        let exit_code = output.status.code().map(i64::from);
        let (status, mut details) = if output.status.success() {
            match on_success(&output, operation.id) {
                Ok(Some(result)) => (
                    OperationStatus::Succeeded,
                    journal_details(
                        classification,
                        resolved_target.as_ref(),
                        github_target.as_ref(),
                        with_push_planning(json!({ "result": result }), &push_planning),
                    ),
                ),
                Ok(None) => (
                    OperationStatus::Succeeded,
                    journal_details(
                        classification,
                        resolved_target.as_ref(),
                        github_target.as_ref(),
                        with_push_planning(json!({}), &push_planning),
                    ),
                ),
                Err(reason) => (
                    OperationStatus::OutcomeUnknown,
                    journal_details(
                        classification,
                        resolved_target.as_ref(),
                        github_target.as_ref(),
                        with_push_planning(
                            json!({
                                "reason": "success_result_not_recorded",
                                "diagnosis": reason,
                            }),
                            &push_planning,
                        ),
                    ),
                ),
            }
        } else if effect == OperationEffect::Read {
            (
                OperationStatus::Failed,
                journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    json!({}),
                ),
            )
        } else if request.provider == OperationProvider::Git
            && git_operation == Some(GitOperationKind::Local)
        {
            // A local Git command can leave the worktree or index in a
            // conflict state, but it cannot have an uncertain remote effect.
            // Keeping it as `outcome_unknown` write-blocked the canonical
            // repository and told the operator to inspect remote state that
            // the command could never have touched (#185).
            (
                OperationStatus::Failed,
                journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    json!({
                        "failure_class": "local_git_command_failed",
                        "remote_contact": "not_applicable",
                        "recovery": "inspect_or_abort_local_worktree_state",
                    }),
                ),
            )
        } else if repeatable_fetch {
            // A failed fetch moved at most its own tracking ref to a value the
            // remote really held. Fetching again is the whole recovery, so
            // `outcome_unknown` would write-block every session for nothing.
            (
                OperationStatus::Failed,
                journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    json!({
                        "failure_class": "repeatable_fetch_failed",
                        "remote_outcome": "not_applicable",
                        "recovery": "fetch_again",
                    }),
                ),
            )
        } else if push_never_listed_remote_refs {
            // Git's own trace shows the push died before any remote answered
            // with its refs, so no ref update was ever sent. Recording that as
            // unknown write-blocked every session over a DNS failure that
            // could not have reached the remote (2026-11-13). Decided before
            // the post-failure remote read, which fails the same way while
            // the network is down.
            (
                OperationStatus::Failed,
                journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    push_failed_before_remote_refs(&push_planning),
                ),
            )
        } else if let Some(unsent) = (request.provider == OperationProvider::Github)
            .then(|| {
                classify_github_unsent_request_if_complete(
                    &request.args,
                    inferred.is_some(),
                    output.status.code(),
                    &output.stderr,
                    output.stderr_truncated,
                )
            })
            .flatten()
        {
            // gh sent no request, so there is nothing to observe: proof
            // before the create observation, which needs the same network.
            (
                OperationStatus::Failed,
                journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    unsent,
                ),
            )
        } else if let Some((status, push_reconciliation)) =
            reconcile_failed_push(cwd, &push_planning, remote_contact)
        {
            (
                status,
                journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    json!({ "push_reconciliation": push_reconciliation }),
                ),
            )
        } else if let Some((status, create_reconciliation)) = match github_target.as_ref() {
            Some(target) => reconcile_failed_github_create_with_deadline(
                cwd,
                &target.display_slug,
                &create_planning,
                &output.stdout,
                output.stdout_truncated,
                admission,
            )
            .ok()
            .flatten(),
            None => None,
        } {
            (
                status,
                journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    json!({ "create_reconciliation": create_reconciliation }),
                ),
            )
        } else if let Some(refusal) = (request.provider == OperationProvider::Github)
            .then(|| {
                classify_github_refusal_if_complete(
                    &request.args,
                    output.status.code(),
                    &output.stderr,
                    output.stderr_truncated,
                )
            })
            .flatten()
        {
            // GitHub said no to the command's only mutation, so nothing was
            // applied. Recording that as unknown write-blocked the repository
            // over a refusal the PR head itself proved (2026-10-03).
            (
                OperationStatus::Failed,
                journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    refusal,
                ),
            )
        } else {
            // A mutating command may have applied a subset of its effects
            // before returning non-zero. Treating that as safely failed would
            // make a blind retry possible, so require external inspection.
            (
                OperationStatus::OutcomeUnknown,
                journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    remote_contact.map_or_else(
                        || json!({}),
                        |remote_contact| {
                            json!({
                                "remote_contact": remote_contact.remote_contact,
                                "remote_write_contact": remote_contact.remote_write_contact,
                                "remote_not_contacted": remote_contact.remote_not_contacted,
                            })
                        },
                    ),
                ),
            )
        };
        if native_jj {
            details["transport"] = json!("jj");
        }
        // One counter per way a failed remote write was settled, so the share
        // that still write-blocks is measurable.
        if is_remote_write && !output.status.success() {
            crate::phase_telemetry::add(
                failed_remote_write_outcome(status, &details),
                Duration::ZERO,
            );
        }
        // Keep complete stderr for failed Git writes: a failed local
        // `merge --ff-only` (main reconcile) is as undiagnosable without it as
        // a refused push (#415). A truncated capture is a prefix, not a tail.
        if request.provider == OperationProvider::Git && !output.status.success() {
            add_failure_stderr_if_complete(&mut details, &output.stderr, output.stderr_truncated);
        }
        if output.stdout_truncated || output.stderr_truncated {
            details["output_truncated"] = json!({
                "stdout": output.stdout_truncated,
                "stderr": output.stderr_truncated,
            });
        }
        // The row leaves `running` on the next statement, after which liveness
        // is no longer consulted, so this is the first moment the heartbeat is
        // redundant rather than load-bearing.
        if let Some(liveness) = operation_heartbeat.as_mut().map(OperationHeartbeat::finish) {
            add_operation_liveness(&mut details, liveness);
        }
        add_coordination_timing(
            &mut details,
            &lock_key,
            lock_wait_started_at,
            lock.as_ref(),
            hooks_ran_outside_lock,
            ref_determination,
            &lanes,
        );
        // The child's result is known from here on. It is journaled to disk
        // before the database is asked, and a busy database is retried and
        // then left to replay instead of losing the result (and write-
        // blocking every session over a write that may have succeeded).
        //
        // Once the journal is on disk, the host lane is finished with the
        // observed outcome and every coordination lock is dropped before the
        // database retries: other sessions' writes then replay this journal
        // before their write-block check instead of queueing behind it.
        let lanes_to_release = (
            lock,
            _git_repository_guard,
            _git_destination_guard,
            _git_common_guard,
        );
        let host_guard_slot = &mut host_guard;
        let recorded = self.record_coordinated_outcome(
            &operation,
            &run_nonce,
            status,
            exit_code,
            &details.to_string(),
            move || {
                if let Some(mut guard) = host_guard_slot.take() {
                    guard.finish(status)?;
                }
                drop(lanes_to_release);
                Ok(())
            },
        )?;
        let outcome_record_pending = recorded.pending;
        let outcome_conflict = recorded.conflict;
        let operation = recorded.operation;
        if should_invalidate_open_pr_listing(request.provider, &request.args, operation.status) {
            self.invalidate_cached_open_pr_listing();
        }
        let created_pull_request_number = (output.status.success()
            && request.provider == OperationProvider::Github
            && !output.stdout_truncated
            && crate::creates_pull_request(&request.args))
        .then(|| crate::pull_request_number_from_output(&String::from_utf8_lossy(&output.stdout)))
        .flatten();
        Ok(CoordinatedOperationReport {
            operation,
            classification,
            resolved_target,
            github_target,
            command_success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            stdout_truncated: output.stdout_truncated,
            stderr_truncated: output.stderr_truncated,
            post_merge_cleanup: None,
            representing_commit: None,
            created_pull_request: created_pull_request_number,
            outcome_record_pending,
            outcome_conflict,
            remote_default_observation,
            pushed_refs: if output.status.success() {
                match &push_planning {
                    PushPlanning::Planned(plan) => plan
                        .destinations
                        .iter()
                        .map(|destination| PushedRef {
                            destination_ref: destination.destination_ref.clone(),
                            proposed_sha: destination.proposed_sha.clone(),
                        })
                        .collect(),
                    _ => Vec::new(),
                }
            } else {
                Vec::new()
            },
        })
    }

    pub fn reconcile_coordinated_operation(
        &mut self,
        operation_id: i64,
        succeeded: bool,
        reason: &str,
    ) -> Result<OperationReconcileReport, BrokerOpError> {
        if reason.trim().is_empty() {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: "operation reconciliation requires a non-empty --reason".into(),
            });
        }
        let operation = self.store().coordinated_operation(operation_id)?.ok_or(
            crate::BrokerError::CoordinatedOperationNotFound(operation_id),
        )?;
        if operation.host_operation_id.is_none()
            && operation.status != OperationStatus::OutcomeUnknown
        {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: format!(
                    "operation {} is {}, not outcome_unknown",
                    operation_id,
                    operation.status.as_str()
                ),
            });
        }
        let status = if succeeded {
            OperationStatus::ReconciledSucceeded
        } else {
            OperationStatus::ReconciledFailed
        };
        if let Some(host_operation_id) = &operation.host_operation_id {
            crate::reconcile_host_operation(
                &self.host_operation_database_path()?,
                host_operation_id,
                succeeded,
            )?;
        }
        let mut details = operation
            .details_json
            .as_deref()
            .and_then(|details| serde_json::from_str::<serde_json::Value>(details).ok())
            .filter(serde_json::Value::is_object)
            .unwrap_or_else(|| json!({}));
        details["reconciliation"] = json!({
            "source": "operator_assertion",
            "operator_reason": reason,
            "outcome": status.as_str(),
        });
        let operation = self.store().transition_coordinated_operation(
            operation_id,
            status,
            operation.exit_code,
            Some(&details.to_string()),
        )?;
        Ok(OperationReconcileReport {
            operation,
            reason: reason.into(),
            source: "operator_assertion",
            outcome: Some(if succeeded { "succeeded" } else { "failed" }.into()),
            reconciled: true,
            evidence: None,
        })
    }

    /// Inspect the current advertised values of an exact-ref push whose
    /// outcome is unknown. The result is a proposal only: current remote state
    /// cannot prove that a ref was never advanced and later rewound, so this
    /// method records evidence without clearing the write barrier.
    pub fn inspect_coordinated_push_operation(
        &mut self,
        operation_id: i64,
        reason: &str,
    ) -> Result<OperationReconcileReport, BrokerOpError> {
        if reason.trim().is_empty() {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: "remote push inspection requires a non-empty --reason".into(),
            });
        }
        let operation = self.store().coordinated_operation(operation_id)?.ok_or(
            crate::BrokerError::CoordinatedOperationNotFound(operation_id),
        )?;
        if operation.status != OperationStatus::OutcomeUnknown {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: format!(
                    "operation {} is {}, not outcome_unknown",
                    operation_id,
                    operation.status.as_str()
                ),
            });
        }
        if operation.provider != OperationProvider::Git
            || operation.effect != OperationEffect::Write
        {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: "remote inspection only supports unknown Git write operations with an exact-ref push plan".into(),
            });
        }

        let details = operation
            .details_json
            .as_deref()
            .and_then(|details| serde_json::from_str::<serde_json::Value>(details).ok())
            .unwrap_or_else(|| json!({}));
        let push = details
            .get("push_reconciliation")
            .filter(|push| push["planning"].as_str() == Some("planned"))
            .ok_or_else(|| BrokerOpError::InvalidCoordinatedOperation {
                reason: "operation has no recorded exact-ref push plan; use operator reconciliation after inspecting the remote".into(),
            })?;
        let plan: ExactPushPlan = serde_json::from_value(push["plan"].clone()).map_err(|_| {
            BrokerOpError::InvalidCoordinatedOperation {
                reason: "operation's exact-ref push plan is incomplete; use operator reconciliation after inspecting the remote".into(),
            }
        })?;
        if plan.remote.trim().is_empty() || plan.destinations.is_empty() {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: "operation's exact-ref push plan has no remote or destination refs".into(),
            });
        }

        let destination_refs = plan
            .destinations
            .iter()
            .map(|destination| destination.destination_ref.clone())
            .collect::<Vec<_>>();
        let observed = {
            let repo = self.repo_handle();
            let mut seen = BTreeSet::new();
            for destination in &plan.destinations {
                let valid_sha =
                    |sha: &str| sha.len() == 40 && sha.bytes().all(|byte| byte.is_ascii_hexdigit());
                if !destination.destination_ref.starts_with("refs/")
                    || repo
                        .validate_push_destination(&destination.destination_ref)
                        .is_err()
                    || !seen.insert(destination.destination_ref.as_str())
                    || !valid_sha(&destination.proposed_sha)
                    || destination
                        .pre_push_sha
                        .as_deref()
                        .is_some_and(|sha| !valid_sha(sha))
                {
                    return Err(BrokerOpError::InvalidCoordinatedOperation {
                        reason: "operation's exact-ref push plan contains an invalid destination or object ID".into(),
                    });
                }
            }
            repo.checked_push_remote_ref_oids(&plan.remote, &operation.repository, &destination_refs)
                .map_err(|_| BrokerOpError::InvalidCoordinatedOperation {
                    reason: "could not inspect every exact destination on the push remote; operation remains outcome_unknown".into(),
                })?
        };

        let observation = classify_exact_push_observation(&plan, &observed);
        let classification = observation.classification;
        let outcome = observation.outcome;
        let evidence = json!({
            "source": "remote_ref_inspection",
            "remote": plan.remote,
            "classification": classification,
            "proposed_outcome": outcome,
            "observation_scope": "current advertised refs; this is not proof of historical state",
            "destinations": observation.destinations,
        });
        let mut details = details;
        details["remote_inspection"] = json!({
            "reason": reason,
            "evidence": evidence,
        });
        let operation = self
            .store()
            .record_unknown_operation_inspection(&operation, &details.to_string())?
            .ok_or_else(|| BrokerOpError::InvalidCoordinatedOperation {
                reason: "operation changed during remote inspection; inspect its current state before trying again".into(),
            })?;
        let reason = match outcome {
            Some(outcome) => format!(
                "remote inspection proposes {outcome}; operator reconciliation is still required"
            ),
            None => format!(
                "remote inspection is inconclusive ({classification}); operation remains outcome_unknown"
            ),
        };
        Ok(OperationReconcileReport {
            operation,
            reason,
            source: "remote_inspection",
            outcome: outcome.map(str::to_string),
            reconciled: false,
            evidence: Some(evidence),
        })
    }
}

#[cfg(test)]
mod tests;
