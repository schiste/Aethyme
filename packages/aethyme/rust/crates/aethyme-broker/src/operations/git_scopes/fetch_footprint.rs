//! Fetch defaults and the refs a fetch touches.

use super::*;

/// Keep brokered fetch output compact and avoid implicit tag transfers unless
/// the caller selects an output or tag mode explicitly, and write no
/// commit-graph unless the caller asks for one: with `fetch.writeCommitGraph`
/// set, a leftover `commit-graph-chain.lock` makes a fetch exit 128 after its
/// refs moved. Ref-limited fetches
/// remain the caller's responsibility because the broker cannot infer which
/// remote refs the task needs. Partial object filters and shallow depth limits
/// are also task/repository-specific, so the broker does not inject them into
/// shared worktrees.
pub(in super::super) fn apply_fetch_defaults(args: &mut Vec<String>) {
    let Some(index) = super::super::git_subcommand_index(args) else {
        return;
    };
    if args.get(index).map(String::as_str) != Some("fetch") {
        return;
    }

    let options_end = args[index + 1..]
        .iter()
        .position(|arg| arg == "--")
        .map(|relative| index + 1 + relative)
        .unwrap_or(args.len());
    let options = &args[index + 1..options_end];
    let output_mode_explicit = options.iter().any(|arg| {
        matches!(
            arg.as_str(),
            "--quiet" | "-q" | "--verbose" | "-v" | "--progress" | "--no-progress"
        )
    });
    let tag_mode_explicit = options
        .iter()
        .any(|arg| matches!(arg.as_str(), "--tags" | "--no-tags"));
    let graph_mode_explicit = options.iter().any(|arg| {
        matches!(
            arg.as_str(),
            "--write-commit-graph" | "--no-write-commit-graph"
        )
    });

    let mut defaults = Vec::with_capacity(3);
    if !output_mode_explicit {
        defaults.push("--quiet".to_owned());
    }
    if !tag_mode_explicit {
        defaults.push("--no-tags".to_owned());
    }
    if !graph_mode_explicit {
        defaults.push("--no-write-commit-graph".to_owned());
    }
    if !defaults.is_empty() {
        drop(args.splice(index + 1..index + 1, defaults));
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct FetchFootprint {
    pub remote: String,
    pub source_ref: String,
    pub destination_ref: String,
}

pub(super) fn ref_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 1024
        && !value.starts_with('-')
        && value.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && !part.starts_with('.')
                && !part.ends_with('.')
                && !part.ends_with(".lock")
        })
        && !value.contains("..")
        && !value.contains("@{")
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'_' | b'-' | b'.'))
}

/// The one fetch spelling with a closed ref footprint: exactly
/// `refs/heads/<branch>` into `refs/remotes/<remote>/<branch>`, quietly, with
/// no tags, no FETCH_HEAD, and no maintenance. It takes that tracking ref's
/// lane instead of the repository-wide one when the repository's
/// configuration proves it.
pub(crate) fn canonical_fetch_args(remote: &str, branch: &str) -> Option<Vec<String>> {
    if !ref_component(remote) || remote.contains('/') || !ref_component(branch) {
        return None;
    }
    let mut args = vec!["fetch".to_owned()];
    args.extend(FETCH_FLAGS.iter().map(|flag| (*flag).to_owned()));
    args.extend([
        "--".into(),
        remote.into(),
        format!("refs/heads/{branch}:refs/remotes/{remote}/{branch}"),
    ]);
    Some(args)
}

pub(in super::super) fn fetch_footprint(args: &[String]) -> Option<FetchFootprint> {
    let [command, tail @ ..] = args else {
        return None;
    };
    if command != "fetch" || tail.len() != FETCH_FLAGS.len() + 3 {
        return None;
    }
    for (actual, required) in tail.iter().zip(FETCH_FLAGS) {
        if actual != required {
            return None;
        }
    }
    let operands = &tail[FETCH_FLAGS.len()..];
    if operands[0] != "--" {
        return None;
    }
    let remote = &operands[1];
    let (source, destination) = operands[2].split_once(':')?;
    let branch = source.strip_prefix("refs/heads/")?;
    if canonical_fetch_args(remote, branch)?.as_slice() != args {
        return None;
    }
    Some(FetchFootprint {
        remote: remote.clone(),
        source_ref: source.into(),
        destination_ref: destination.into(),
    })
}
