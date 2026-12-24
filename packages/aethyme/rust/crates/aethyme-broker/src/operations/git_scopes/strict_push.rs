//! The strict spelling of a session push.

use super::*;

pub(in super::super) fn resource_scope(args: &[String]) -> Option<String> {
    if let Some(fetch) = fetch_footprint(args) {
        return Some(format!("git-ref/{}", fetch.source_ref));
    }
    strict_push(args).map(|push| format!("git-ref/refs/heads/{}", push.branch))
}

/// The one push spelling with a closed ref footprint: an exact object ID to
/// one branch, no implicit tags, options ended before the remote.
pub(super) struct StrictPush<'a> {
    pub(in super::super) remote: &'a str,
    pub(in super::super) branch: &'a str,
}

impl StrictPush<'_> {
    /// A literal URL selects an anonymous remote, which updates no local ref.
    pub(super) fn named_remote(&self) -> bool {
        !(self.remote.starts_with("https://") || self.remote.starts_with("ssh://"))
    }
}

pub(super) fn strict_push(args: &[String]) -> Option<StrictPush<'_>> {
    // A literal URL updates no local ref. A configured remote name also
    // updates exactly `refs/remotes/<name>/<branch>`, provided its fetch
    // refmap is the standard one, which `validate_repository` proves under
    // the lock; that ref is then locked like a fetch destination. Mutable
    // source names, implicit tags and multi-ref pushes stay wide.
    let [command, no_tags, porcelain, separator, remote, refspec] = args else {
        return None;
    };
    if command != "push"
        || no_tags != "--no-follow-tags"
        || porcelain != "--porcelain"
        || separator != "--"
        || !(remote.starts_with("https://")
            || remote.starts_with("ssh://")
            || (ref_component(remote) && !remote.contains('/')))
    {
        return None;
    }
    let (source, destination) = refspec.split_once(':')?;
    if source.len() != 40 || !source.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let branch = destination.strip_prefix("refs/heads/")?;
    ref_component(branch).then_some(StrictPush {
        remote: remote.as_str(),
        branch,
    })
}

/// Exact spelling `broker push` uses for a session branch when the strict
/// profile is available.
pub(crate) fn strict_push_args(remote: &str, source: &str, branch_ref: &str) -> Vec<String> {
    vec![
        "push".into(),
        "--no-follow-tags".into(),
        "--porcelain".into(),
        "--".into(),
        remote.into(),
        format!("{source}:{branch_ref}"),
    ]
}
