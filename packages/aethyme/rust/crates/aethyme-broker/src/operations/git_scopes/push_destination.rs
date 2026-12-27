//! The destination of a strict push.

use super::*;

/// The strict spelling of `push <remote> <sha>:refs/heads/<branch>`, the
/// spelling `broker push` falls back to when the strict profile is refused.
pub(in super::super) fn strict_equivalent_of_plain_push(args: &[String]) -> Option<Vec<String>> {
    let [command, remote, refspec] = args else {
        return None;
    };
    if command != "push" {
        return None;
    }
    let (source, destination) = refspec.split_once(':')?;
    let strict = strict_push_args(remote, source, destination);
    strict_push(&strict).is_some().then_some(strict)
}

/// The branch a strict push writes, as `refs/heads/<branch>`.
pub(in super::super) fn strict_push_destination(args: &[String]) -> Option<String> {
    strict_push(args).map(|push| format!("refs/heads/{}", push.branch))
}

/// The one local ref a strictly profiled operation writes besides its lane
/// ref: a fetch's tracking destination, or the tracking ref a push to a
/// configured remote name updates. Two operations writing the same local ref
/// serialise on it even when they reach the remote through different keys.
pub(in super::super) fn local_destination_ref(args: &[String]) -> Option<String> {
    if let Some(fetch) = fetch_footprint(args) {
        return Some(fetch.destination_ref);
    }
    strict_push(args)
        .filter(|push| push.named_remote())
        .map(|push| format!("refs/remotes/{}/{}", push.remote, push.branch))
}
