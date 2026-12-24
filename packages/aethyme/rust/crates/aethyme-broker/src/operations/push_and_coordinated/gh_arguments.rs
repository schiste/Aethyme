//! Flags of gh commands.

use super::*;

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
pub(super) fn gh_flag_takes_value(
    flag: &str,
    typed_fields: bool,
    subcommand: Option<(&str, &str)>,
) -> bool {
    if flag == "-f" {
        return typed_fields;
    }
    !gh_command_switches(subcommand).contains(&flag) && GH_VALUE_FLAGS.contains(&flag)
}

/// Whether `-F` is the body (or release-notes) file flag for this command.
/// Under `api` and `workflow` it is a typed field; elsewhere it may not exist.
pub(super) fn gh_short_flag_is_body_file(command: Option<(&str, &str)>) -> bool {
    matches!(
        command,
        Some(("pr", "create" | "edit" | "comment" | "review" | "merge"))
            | Some(("issue", "create" | "edit" | "comment"))
            | Some(("release", "create" | "edit"))
    )
}
