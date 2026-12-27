//! Classifying the shape of a push.

use super::*;

pub(super) fn is_push(args: &[String]) -> bool {
    git_subcommand_args(args)
        .and_then(|args| args.first())
        .is_some_and(|command| command == "push")
}

/// The shape of a brokered `git push`, exported to the repository's hooks as
/// `AETHYME_PUSH_KIND` (#264).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PushKind {
    /// Every ref update deletes a remote ref; nothing new can reach the remote.
    DeleteOnly,
    /// Every ref update sends local content.
    Update,
    /// Deletions and updates together, or a shape the broker cannot classify
    /// with certainty. Treated like an update: hooks verify as before.
    Mixed,
}

impl PushKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            PushKind::DeleteOnly => "delete-only",
            PushKind::Update => "update",
            PushKind::Mixed => "mixed",
        }
    }
}

/// What the hooks of a brokered push are told about it (#264).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PushShape {
    pub(crate) kind: PushKind,
    /// The refspecs as given, one per entry; empty when the push names none.
    pub(crate) refs: Vec<String>,
}

/// Classify a `git push` from its exact arguments.
///
/// A push is `delete-only` only when every refspec is provably a deletion:
/// `--delete`/`-d` with plain ref names, or `:<dst>` refspecs. Anything the
/// parser does not fully understand -- an unknown option that may take a value,
/// a set-expanding option such as `--all` or `--mirror`, or no refspec at all
/// (which pushes whatever `push.default` selects) -- is `mixed`, so the
/// repository's hooks verify exactly as they did before.
pub(crate) fn classify_push(args: &[String]) -> Option<PushShape> {
    let args = git_subcommand_args(args)?;
    if args.first().map(String::as_str) != Some("push") {
        return None;
    }
    let mixed = |refs: Vec<String>| {
        Some(PushShape {
            kind: PushKind::Mixed,
            refs,
        })
    };
    let mut delete_flag = false;
    let mut positionals: Vec<String> = Vec::new();
    let mut tokens = args[1..].iter();
    let mut options_ended = false;
    while let Some(token) = tokens.next() {
        if options_ended || !token.starts_with('-') || token == "-" {
            positionals.push(token.clone());
            continue;
        }
        match token.as_str() {
            "--" => options_ended = true,
            "--delete" | "-d" => delete_flag = true,
            // Flags that change neither the set of refs nor whether content
            // is sent.
            "--force"
            | "-f"
            | "--force-with-lease"
            | "--force-if-includes"
            | "--no-force-if-includes"
            | "--set-upstream"
            | "-u"
            | "--atomic"
            | "--no-atomic"
            | "--quiet"
            | "-q"
            | "--verbose"
            | "-v"
            | "--progress"
            | "--no-progress"
            | "--porcelain"
            | "--no-verify"
            | "--verify"
            | "--thin"
            | "--no-thin"
            | "--signed"
            | "--no-signed"
            | "--ipv4"
            | "-4"
            | "--ipv6"
            | "-6"
            | "--no-recurse-submodules" => {}
            // Value-taking options given as a separate argument.
            "--push-option" | "-o" | "--repo" | "--receive-pack" | "--exec" => {
                if tokens.next().is_none() {
                    return mixed(positionals);
                }
            }
            _ => {
                let self_contained = [
                    "--force-with-lease=",
                    "--push-option=",
                    "--repo=",
                    "--receive-pack=",
                    "--exec=",
                    "--signed=",
                    "--recurse-submodules=",
                ]
                .iter()
                .any(|prefix| token.starts_with(prefix));
                if !self_contained {
                    // `--all`, `--mirror`, `--tags`, `--prune`, `--follow-tags`
                    // expand the ref set; anything unknown might take a value.
                    return mixed(positionals);
                }
            }
        }
    }
    // The first positional names the remote; the rest are refspecs.
    let refs: Vec<String> = positionals.into_iter().skip(1).collect();
    if refs.is_empty() {
        return mixed(refs);
    }
    let mut deletions = 0;
    let mut updates = 0;
    for refspec in &refs {
        let bare = refspec.strip_prefix('+').unwrap_or(refspec);
        if bare.is_empty() {
            return mixed(refs);
        }
        if delete_flag {
            // `--delete` takes plain ref names; a `src:dst` with it is an error
            // Git reports, so the broker does not guess.
            if bare.contains(':') {
                return mixed(refs);
            }
            deletions += 1;
        } else if let Some(destination) = bare.strip_prefix(':') {
            if destination.is_empty() || destination.contains(':') {
                // `:` alone pushes matching refs.
                return mixed(refs);
            }
            deletions += 1;
        } else {
            updates += 1;
        }
    }
    let kind = match (deletions, updates) {
        (_, 0) => PushKind::DeleteOnly,
        (0, _) => PushKind::Update,
        _ => PushKind::Mixed,
    };
    Some(PushShape { kind, refs })
}

/// Tell the repository's hooks what this push is, overriding anything the
/// caller's environment carried under the same names.
pub(super) fn export_push_shape(command: &mut Command, shape: Option<&PushShape>) {
    match shape {
        Some(shape) => {
            command.env("AETHYME_PUSH_KIND", shape.kind.as_str());
            command.env("AETHYME_PUSH_REFS", shape.refs.join("\n"));
        }
        None => {
            command.env_remove("AETHYME_PUSH_KIND");
            command.env_remove("AETHYME_PUSH_REFS");
        }
    }
}
