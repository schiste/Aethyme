//! Classifying a git command.

use super::*;

pub fn classify_git(args: &[String]) -> Option<OperationEffect> {
    let args = git_subcommand_args(args)?;
    let command = args.first()?.as_str();
    match command {
        "status" | "diff" | "log" | "show" | "rev-parse" | "ls-files" | "ls-tree" | "cat-file"
        | "grep" | "blame" | "describe" | "shortlog" | "whatchanged" | "merge-base"
        | "name-rev" | "for-each-ref" | "check-ignore" | "count-objects" | "fsck" | "help"
        | "ls-remote" | "version" | "--version" | "rev-list" | "show-ref" | "show-branch"
        | "cherry" | "range-diff" | "var" | "check-attr" | "check-ref-format" | "verify-commit"
        | "verify-tag" | "diff-tree" | "diff-index" | "diff-files" => Some(OperationEffect::Read),
        "config" => {
            let reads = has_any(
                args,
                &[
                    "--get",
                    "--get-all",
                    "--get-regexp",
                    "--get-urlmatch",
                    "--list",
                    "-l",
                ],
            ) || matches!(args.get(1).map(String::as_str), Some("get" | "list"));
            Some(if reads {
                OperationEffect::Read
            } else {
                OperationEffect::Write
            })
        }
        "update-ref" => Some(
            if has_short_flag(args, 'd') || has_any(args, &["--stdin"]) {
                OperationEffect::Destructive
            } else {
                OperationEffect::Write
            },
        ),
        "send-pack" => Some(
            if has_any(args, &["--force", "--mirror"]) || has_forced_refspec(args) {
                OperationEffect::Destructive
            } else {
                OperationEffect::Write
            },
        ),
        "branch" => {
            if has_any(args, &["--delete", "--force"])
                || ['d', 'D', 'f', 'M', 'C']
                    .into_iter()
                    .any(|flag| has_short_flag(args, flag))
            {
                Some(OperationEffect::Destructive)
            } else if args.len() == 1
                || has_any(
                    args,
                    &[
                        "-l",
                        "--list",
                        "-a",
                        "--all",
                        "-r",
                        "--remotes",
                        "-v",
                        "-vv",
                        "--verbose",
                        "--show-current",
                        "--contains",
                        "--no-contains",
                        "--merged",
                        "--no-merged",
                    ],
                )
            {
                Some(OperationEffect::Read)
            } else {
                Some(OperationEffect::Write)
            }
        }
        "tag" => {
            if has_any(args, &["--delete", "--force"])
                || has_short_flag(args, 'd')
                || has_short_flag(args, 'f')
            {
                Some(OperationEffect::Destructive)
            } else if args.len() == 1 || has_any(args, &["-l", "--list", "--contains"]) {
                Some(OperationEffect::Read)
            } else {
                Some(OperationEffect::Write)
            }
        }
        "remote" => {
            if args.len() == 1
                || has_any(args, &["-v", "--verbose", "get-url", "show"])
                    && !has_any(
                        args,
                        &["add", "remove", "rename", "set-url", "prune", "update"],
                    )
            {
                Some(OperationEffect::Read)
            } else if has_any(args, &["remove", "rm", "set-url"]) {
                Some(OperationEffect::Destructive)
            } else {
                Some(OperationEffect::Write)
            }
        }
        "push" => {
            let destructive = args.iter().any(|arg| {
                matches!(
                    arg.as_str(),
                    "--force" | "--force-with-lease" | "--delete" | "--mirror" | "--prune"
                ) || arg.starts_with("--force-with-lease=")
                    || (arg.starts_with(':') && arg.len() > 1)
            }) || has_short_flag(args, 'f')
                || has_short_flag(args, 'd')
                || has_forced_refspec(args);
            Some(if destructive {
                OperationEffect::Destructive
            } else {
                OperationEffect::Write
            })
        }
        "reset" if has_any(args, &["--hard", "--merge", "--keep"]) => {
            Some(OperationEffect::Destructive)
        }
        "clean"
            if has_any(args, &["--force"])
                || ['f', 'd', 'x', 'X']
                    .into_iter()
                    .any(|flag| has_short_flag(args, flag)) =>
        {
            Some(OperationEffect::Destructive)
        }
        // Only these closed maintenance profiles avoid reachability pruning.
        // Keep the repository-wide coordinator lane (no narrow resource scope).
        "maintenance"
            if args.iter().map(String::as_str).eq([
                "maintenance",
                "run",
                "--task=loose-objects",
            ]) || args.iter().map(String::as_str).eq([
                "maintenance",
                "run",
                "--no-quiet",
                "--task=loose-objects",
            ]) =>
        {
            Some(OperationEffect::Write)
        }
        "maintenance" | "gc" | "prune" | "prune-packed" | "repack" => {
            Some(OperationEffect::Destructive)
        }
        "rerere"
            if args
                .get(1)
                .is_some_and(|action| matches!(action.as_str(), "gc" | "clear" | "forget")) =>
        {
            Some(OperationEffect::Destructive)
        }
        "reflog" if has_any(args, &["delete", "expire"]) => Some(OperationEffect::Destructive),
        "add" | "am" | "apply" | "checkout" | "cherry-pick" | "clone" | "commit" | "fetch"
        | "init" | "merge" | "mv" | "notes" | "pull" | "rebase" | "replace" | "restore"
        | "revert" | "rm" | "stash" | "submodule" | "switch" | "worktree" | "reset" | "clean"
        | "reflog" => Some(OperationEffect::Write),
        _ => None,
    }
}
