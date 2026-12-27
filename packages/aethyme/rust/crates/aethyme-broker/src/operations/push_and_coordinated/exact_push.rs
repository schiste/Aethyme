//! Planning an exact push.

use super::*;

pub(super) fn plan_exact_push(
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
pub(super) fn plan_exact_push_observing(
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
