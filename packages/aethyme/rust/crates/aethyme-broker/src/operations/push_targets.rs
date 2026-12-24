//! The branches a git push targets.

use super::*;

/// The branch refs an explicit Git push may advance or rewrite. A push with
/// implicit, wildcard, or set-expanding ref selection is rejected by the
/// coordinated-operation guard instead of guessing what Git configuration
/// will update.
#[derive(Debug, Default)]
pub(super) struct GitPushBranchTargets {
    pub(super) advance: Vec<String>,
    pub(super) rewrite: Vec<String>,
}

impl GitPushBranchTargets {
    pub(super) fn all(&self) -> Vec<String> {
        self.rewrite.iter().chain(&self.advance).cloned().collect()
    }
}

/// Parse the branch targets of push and send-pack. Ok(None) means the argv
/// names another Git subcommand; an error means Git can select or update
/// refs in a way this parser cannot safely classify.
pub(super) fn git_push_branch_targets(
    argv: &[String],
) -> Result<Option<GitPushBranchTargets>, String> {
    let Some(args) = git_subcommand_args(argv) else {
        return Ok(None);
    };
    let Some((command, rest)) = args.split_first() else {
        return Ok(None);
    };
    if !matches!(command.as_str(), "push" | "send-pack") {
        return Ok(None);
    }

    let mut positionals = Vec::new();
    let mut force_all = false;
    let mut delete_all = false;
    let mut expands_refs = None;
    let mut index = 0;
    let mut end_of_options = false;
    while index < rest.len() {
        let arg = rest[index].as_str();
        index += 1;
        if end_of_options {
            positionals.push(arg);
            continue;
        }
        if arg == "--" {
            end_of_options = true;
            continue;
        }
        match arg {
            "--force" | "--force-if-includes" | "--force-with-lease" => force_all = true,
            "--delete" => delete_all = true,
            "--all" | "--branches" | "--mirror" | "--prune" => {
                expands_refs = Some(arg);
            }
            "-o"
            | "--push-option"
            | "--repo"
            | "--receive-pack"
            | "--exec"
            | "--recurse-submodules" => {
                if index == rest.len() {
                    return Err(format!("{arg} is missing its value"));
                }
                index += 1;
            }
            "--atomic" | "--dry-run" | "--follow-tags" | "--no-follow-tags" | "--no-verify"
            | "--tags" | "--porcelain" | "--progress" | "--no-progress" | "--quiet"
            | "--verbose" | "--set-upstream" | "--signed" | "--no-signed" | "--thin"
            | "--no-thin" | "--ipv4" | "--ipv6" => {}
            _ if arg.starts_with("--force-with-lease=") => force_all = true,
            _ if arg.starts_with("--push-option=")
                || arg.starts_with("--repo=")
                || arg.starts_with("--receive-pack=")
                || arg.starts_with("--exec=")
                || arg.starts_with("--recurse-submodules=")
                || arg.starts_with("--signed=") => {}
            _ if arg.starts_with('-') => {
                let Some(flags) = arg.strip_prefix('-') else {
                    unreachable!();
                };
                if flags.is_empty() || flags.starts_with('-') {
                    return Err(format!("unrecognized push option {arg:?}"));
                }
                for (offset, flag) in flags.char_indices() {
                    match flag {
                        'f' => force_all = true,
                        'd' => delete_all = true,
                        'u' | 'q' | 'v' | 'n' | '4' | '6' => {}
                        'o' => {
                            let attached = flags.get(offset + flag.len_utf8()..).unwrap_or("");
                            if attached.is_empty() {
                                if index == rest.len() {
                                    return Err("-o is missing its value".into());
                                }
                                index += 1;
                            }
                            break;
                        }
                        _ => return Err(format!("unrecognized push option {arg:?}")),
                    }
                }
            }
            _ => positionals.push(arg),
        }
    }

    if let Some(mode) = expands_refs {
        return Err(format!(
            "{mode} selects additional refs outside explicit refspecs"
        ));
    }
    if positionals.is_empty() {
        return Err("no explicit remote was supplied".into());
    }
    let refspecs = &positionals[1..];
    if refspecs.is_empty() {
        return Err("no explicit refspec was supplied; Git configuration selects the refs".into());
    }

    let mut targets = GitPushBranchTargets::default();
    for refspec in refspecs {
        let forced = refspec.starts_with('+');
        let refspec = refspec.strip_prefix('+').unwrap_or(refspec);
        if refspec.is_empty() || refspec.starts_with('+') {
            return Err(format!("invalid or ambiguous refspec {refspec:?}"));
        }
        if refspec.matches(':').count() > 1 {
            return Err(format!("refspec {refspec:?} contains multiple separators"));
        }
        if refspec.chars().any(|ch| matches!(ch, '*' | '?' | '[')) {
            return Err(format!(
                "wildcard refspec {refspec:?} expands the target set"
            ));
        }
        let destination = if delete_all {
            refspec.split_once(':').map_or(refspec, |(_, dst)| dst)
        } else if let Some((source, destination)) = refspec.split_once(':') {
            if destination.contains(':') {
                return Err(format!("refspec {refspec:?} contains multiple separators"));
            }
            if destination.is_empty() {
                source
            } else {
                destination
            }
        } else {
            if refspec == "HEAD" || refspec.contains("@{") {
                return Err(format!(
                    "refspec {refspec:?} needs repository state to determine its destination"
                ));
            }
            refspec
        };
        if destination.is_empty() || destination == "HEAD" || destination.contains("@{") {
            return Err(format!(
                "refspec {refspec:?} has an unresolvable destination"
            ));
        }
        let Some(branch) = push_branch_name(destination)? else {
            continue;
        };
        if force_all || forced || delete_all || refspec.starts_with(':') {
            targets.rewrite.push(branch);
        } else {
            targets.advance.push(branch);
        }
    }
    Ok(Some(targets))
}
