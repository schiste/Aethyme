//! Pinning push sources and upstream.

use super::*;

// Freeze the source objects before hooks run. A session-local commit may move
// a named ref without taking the remote operation lane.
pub(super) fn pin_push_sources(args: &[String], plan: &ExactPushPlan) -> Option<Vec<String>> {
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
pub(super) fn push_sets_upstream(args: &[String]) -> bool {
    git_subcommand_args(args).is_some_and(|args| {
        args.iter().skip(1).any(|arg| {
            arg == "--set-upstream"
                || (arg.starts_with('-') && !arg.starts_with("--") && arg.contains('u'))
        })
    })
}
