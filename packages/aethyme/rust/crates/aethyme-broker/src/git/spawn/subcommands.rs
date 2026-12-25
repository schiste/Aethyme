//! Naming a command line's subcommand and whether it only reads.

use super::*;

/// The subcommand of a Git argument list (past global options) and the
/// words after it.
fn git_subcommand_and_rest<'a>(args: &[&'a str]) -> Option<(&'a str, Vec<&'a str>)> {
    let mut words = args.iter().copied();
    let subcommand = loop {
        match words.next() {
            Some("-c" | "-C" | "--git-dir" | "--work-tree" | "--namespace") => {
                words.next();
            }
            Some(option) if option.starts_with('-') => {}
            Some(subcommand) => break subcommand,
            None => return None,
        }
    };
    Some((subcommand, words.collect()))
}

/// A bounded, operation-named key for the Git child `args` start, for the
/// per-subcommand breakdown of `subprocess_git`. Never an argument value:
/// an unknown subcommand is `other`, so no path, ref or id can reach a
/// metric field.
pub(crate) fn git_subcommand_key(args: &[&str]) -> &'static str {
    let Some((subcommand, rest)) = git_subcommand_and_rest(args) else {
        return "other";
    };
    match (subcommand, rest.first().copied()) {
        ("worktree", Some("list")) => "worktree_list",
        ("worktree", Some("remove")) => "worktree_remove",
        ("worktree", Some("prune")) => "worktree_prune",
        ("worktree", _) => "worktree_other",
        ("stash", Some("list")) => "stash_list",
        ("stash", _) => "stash_other",
        ("status", _) => "status",
        ("diff", _) => "diff",
        ("diff-index", _) => "diff_index",
        ("diff-tree", _) => "diff_tree",
        ("ls-files", _) => "ls_files",
        ("ls-tree", _) => "ls_tree",
        ("rev-parse", _) => "rev_parse",
        ("rev-list", _) => "rev_list",
        ("merge-base", _) => "merge_base",
        ("for-each-ref", _) => "for_each_ref",
        ("show-ref", _) => "show_ref",
        ("cat-file", _) => "cat_file",
        ("log", _) => "log",
        ("show", _) => "show",
        ("check-ignore", _) => "check_ignore",
        ("config", _) => "config",
        ("fetch", _) => "fetch",
        ("push", _) => "push",
        ("branch", _) => "branch",
        ("update-ref", _) => "update_ref",
        ("symbolic-ref", _) => "symbolic_ref",
        ("checkout", _) => "checkout",
        ("switch", _) => "switch",
        ("clean", _) => "clean",
        ("rm", _) => "rm",
        ("gc", _) => "gc",
        ("count-objects", _) => "count_objects",
        _ => "other",
    }
}

/// Git subcommands that only read, judged from the arguments: the only
/// Git children of a throttled process given an ordinary disk priority.
/// Anything not known to be a read keeps the inherited throttle.
pub(crate) fn git_subcommand_is_read_only(args: &[&str]) -> bool {
    let Some((subcommand, rest)) = git_subcommand_and_rest(args) else {
        return false;
    };
    match subcommand {
        "status" | "diff" | "diff-index" | "diff-files" | "diff-tree" | "ls-files" | "ls-tree"
        | "rev-parse" | "rev-list" | "merge-base" | "for-each-ref" | "show-ref" | "cat-file"
        | "log" | "show" | "name-rev" | "describe" | "check-ignore" | "check-attr"
        | "count-objects" | "var" | "grep" | "blame" => true,
        "worktree" | "stash" => rest.first() == Some(&"list"),
        "bundle" => matches!(rest.first(), Some(&"verify" | &"list-heads")),
        "config" => rest.iter().any(|word| {
            matches!(
                *word,
                "--get" | "--get-all" | "--get-regexp" | "-l" | "--list"
            )
        }),
        _ => false,
    }
}

/// Whether `args` run a Git subcommand that talks to a remote and so starts
/// children that can outlive Git (a remote helper or `ssh` for every one of
/// them, `index-pack` or `pack-objects` for a transfer). Walks the argument
/// list itself, so an option value with spaces (a path) cannot be mistaken
/// for the subcommand; an argument that is a whole display string
/// (`ls-remote --refs <endpoint> ...`) is judged by its first word.
pub(in super::super) fn git_subcommand_transfers(args: &[&str]) -> bool {
    let mut words = args.iter().copied();
    let subcommand = loop {
        match words.next() {
            Some("-c" | "-C" | "--git-dir" | "--work-tree" | "--namespace") => {
                words.next();
            }
            Some(option) if option.starts_with('-') => {}
            Some(subcommand) => break subcommand,
            None => return false,
        }
    };
    matches!(
        subcommand.split_whitespace().next(),
        Some("fetch" | "push" | "pull" | "ls-remote" | "clone")
    )
}
