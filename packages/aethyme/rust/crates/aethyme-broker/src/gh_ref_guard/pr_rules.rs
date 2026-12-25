//! Rules for `pr` commands and downloads.

use super::*;

/// `pr create` must name its head as exactly one separate `--head <name>` or
/// `-H <name>` pair; any other spelling, or none, could make gh push.
pub(super) fn require_explicit_head(tokens: &[&str]) -> Result<(), String> {
    let mut head = false;
    let mut iter = tokens.iter();
    while let Some(&token) = iter.next() {
        if matches!(token, "--head" | "-H") {
            match iter.next() {
                Some(name) if !head && !name.is_empty() && !name.starts_with('-') => head = true,
                _ => return Err("a repeated or missing --head value".into()),
            }
        } else if token.starts_with("--head")
            || token
                .strip_prefix('-')
                .is_some_and(|cluster| !cluster.starts_with('-') && cluster.contains('H'))
        {
            return Err(format!(
                "head option spelled {token:?}; use `--head <name>`"
            ));
        }
    }
    if head {
        Ok(())
    } else {
        Err("`gh pr create` without --head pushes the current branch with git".into())
    }
}

/// `pr edit|create` may set the base only as a separate `--base <name>` or
/// `-B <name>` pair, at most once. Any other token that could spell the base
/// option (`--base=…`, `-Bname`, a cluster containing `B`) is unverifiable.
pub(super) fn assess_pr_base(tokens: &[&str]) -> Verdict {
    let mut base = None;
    let mut iter = tokens.iter();
    while let Some(&token) = iter.next() {
        if matches!(token, "--base" | "-B") {
            match (iter.next(), base.is_none()) {
                (Some(name), true) if !name.is_empty() && !name.starts_with('-') => {
                    base = Some((*name).to_string());
                }
                _ => return unverifiable("a repeated or missing --base value"),
            }
        } else if token.starts_with("--base")
            || token
                .strip_prefix('-')
                .is_some_and(|cluster| !cluster.starts_with('-') && cluster.contains('B'))
        {
            return unverifiable(format!(
                "base option spelled {token:?}; use `--base <name>`"
            ));
        }
    }
    match base {
        Some(base) => Verdict::PrBase(base),
        None => Verdict::NoRefWrite,
    }
}

/// A download with no destination of its own: one optional positional
/// operand and only name or pattern filters, each as a separate pair. Every
/// destination option (`-D`, `--dir`, `-O`, `--output`, `--clobber`,
/// `--archive` ...) and any other token is unverifiable.
pub(super) fn assess_download(command: &str, tokens: &[&str]) -> Verdict {
    let filters: &[&str] = if command == "run" {
        &["-n", "--name", "-p", "--pattern"]
    } else {
        &["-p", "--pattern"]
    };
    let mut operand = false;
    let mut iter = tokens.iter();
    while let Some(&token) = iter.next() {
        if filters.contains(&token) {
            match iter.next() {
                Some(value) if !value.starts_with('-') => continue,
                _ => return unverifiable("a download filter without a value"),
            }
        }
        if !token.starts_with('-') && !operand {
            operand = true;
            continue;
        }
        return unverifiable(format!(
            "`gh {command} download` token {token:?} can choose where files are written; \
             only a download into the working directory is accepted"
        ));
    }
    Verdict::DownloadHere
}

pub(super) fn assess_pr_merge(tokens: &[&str]) -> Verdict {
    let mut number = None;
    let mut method = None;
    let mut deletes_head = false;
    let mut match_head_commit = None;
    let mut iter = tokens.iter();
    while let Some(&token) = iter.next() {
        match token {
            "--merge" | "--squash" | "--rebase" if method.is_none() => method = Some(token),
            "-d" | "--delete-branch" if !deletes_head => deletes_head = true,
            "--match-head-commit" if match_head_commit.is_none() => match iter.next() {
                Some(sha) if is_hex_sha(sha) => match_head_commit = Some((*sha).to_string()),
                _ => return unverifiable("--match-head-commit needs a lowercase hex sha"),
            },
            _ if is_number(token) && number.is_none() => number = Some(token.to_string()),
            _ => {
                return unverifiable(format!(
                    "`gh pr merge` token {token:?} is outside the exact form \
                     `pr merge <N> --merge|--squash|--rebase [-d] [--match-head-commit <sha>]`"
                ));
            }
        }
    }
    match (number, method) {
        (Some(number), Some(_)) => Verdict::PrMerge {
            number,
            deletes_head,
            match_head_commit,
        },
        _ => unverifiable(
            "`gh pr merge` needs a PR number and exactly one of --merge, --squash or --rebase",
        ),
    }
}
