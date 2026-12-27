//! Whether a `gh` command may write a branch ref, decided by allowlist (#393).
//!
//! Interpreting gh's option grammar is how the earlier guard was bypassed:
//! every difference between this parser and gh's is a way past it. So this
//! module does not interpret options. It compares tokens for equality:
//!
//! - [`Verdict::NoRefWrite`]: the command and action are on a short list that
//!   cannot write a branch ref, or the call is a `gh api` read whose every
//!   token is on a read-only allowlist, or the exact review-thread identity
//!   lookup below.
//! - [`Verdict::PrMerge`]: exactly `pr merge <N> (--merge|--squash|--rebase)
//!   [-d|--delete-branch] [--match-head-commit <sha>]`, in any order, each at
//!   most once and nothing else.
//! - [`Verdict::DeleteBranch`]: exactly `api -X DELETE
//!   repos/<owner>/<repo>/git/refs/heads/<branch>` for the target repository.
//! - [`Verdict::SafeWrite`]: an exact `gh api -X POST|PATCH|DELETE` write to
//!   one of a few comment, review, label and issue endpoints, or one of the
//!   exact review-thread GraphQL mutations below, which cannot touch a git ref.
//! - [`Verdict::Unverifiable`]: everything else. The caller refuses it when a
//!   shared branch could be involved; operator acknowledgement cannot bypass
//!   that protection.
//!
//! There is no fall-through that allows: every branch of [`assess`] that is
//! not an exact match returns `Unverifiable`.

use sha2::{Digest, Sha256};

mod api;
mod api_writes;
mod argument_shapes;
mod assessment;
mod issue_writes;
mod pr_rules;
mod review_threads;
mod thread_scopes;

use api::assess_api;
use api_writes::is_plain_label;
use api_writes::is_safe_write;
use argument_shapes::is_close_or_reopen;
use argument_shapes::is_hex_sha;
use argument_shapes::is_number;
use argument_shapes::unverifiable;
pub(crate) use assessment::assess;
pub(crate) use issue_writes::is_issue_dependency_write;
pub(crate) use issue_writes::is_sub_issue_removal;
pub(crate) use issue_writes::is_sub_issue_write;
use pr_rules::assess_download;
use pr_rules::assess_pr_base;
use pr_rules::assess_pr_merge;
use pr_rules::require_explicit_head;
pub(crate) use review_threads::is_review_thread_lookup;
pub(crate) use review_threads::is_review_thread_node_id;
use review_threads::parse_review_thread_request;
use review_threads::parsed_review_thread_request;
pub(crate) use thread_scopes::review_thread_mutation_fields;
pub(crate) use thread_scopes::review_thread_resource_scope;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    NoRefWrite,
    PrMerge {
        number: String,
        deletes_head: bool,
        match_head_commit: Option<String>,
    },
    DeleteBranch(String),
    /// Exactly `pr update-branch <N>`: merges the base into the PR's head
    /// branch, whose owner the caller checks.
    PrUpdateBranch(String),
    /// `pr edit|create` setting the base branch to this exact name, which a
    /// later merge would advance; the caller checks its owner.
    PrBase(String),
    /// Exactly `run download [<id>] [-n <name>]… [-p <pattern>]…` or
    /// `release download [<tag>] [-p <pattern>]…`: files land in the working
    /// directory, which the caller requires to be the session worktree root.
    DownloadHere,
    /// An exact `gh api` write to a comment, review, label or issue endpoint,
    /// or an allowlisted review-thread GraphQL mutation, which cannot touch a
    /// git ref.
    SafeWrite,
    Unverifiable(String),
}

/// `(command, action)` pairs that cannot write a branch ref. `*` matches any
/// action. Anything absent, including every alias and extension, is not here.
const NO_REF_WRITE: &[(&str, &str)] = &[
    ("--version", "*"),
    ("version", "*"),
    ("help", "*"),
    ("status", "*"),
    ("search", "*"),
    ("completion", "*"),
    ("auth", "*"),
    ("alias", "*"),
    // Not `issue develop`, whose `--checkout` runs a local git fetch and
    // checkout on the repository's configuration.
    ("issue", "view"),
    ("issue", "list"),
    ("issue", "status"),
    ("issue", "comment"),
    ("issue", "edit"),
    ("issue", "close"),
    ("issue", "reopen"),
    ("issue", "create"),
    ("issue", "lock"),
    ("issue", "unlock"),
    ("issue", "pin"),
    ("issue", "unpin"),
    ("issue", "transfer"),
    ("issue", "delete"),
    ("label", "*"),
    ("project", "*"),
    // Not `gist clone`, which runs git on the user's configuration.
    ("gist", "list"),
    ("gist", "view"),
    ("gist", "create"),
    ("gist", "edit"),
    ("gist", "delete"),
    ("gist", "rename"),
    ("ssh-key", "*"),
    ("gpg-key", "*"),
    ("org", "*"),
    ("ruleset", "*"),
    ("attestation", "*"),
    ("secret", "*"),
    ("variable", "*"),
    ("cache", "*"),
    // Dispatching, re-running or cancelling a workflow writes no ref itself.
    ("run", "*"),
    ("workflow", "*"),
    // Releases and their tags; tags are never session branches.
    ("release", "*"),
    // Listing or removing an extension runs nothing. Installing or upgrading
    // one runs git on the user's configuration, and `exec` runs it.
    ("extension", "list"),
    ("extension", "remove"),
    ("extension", "search"),
    ("extension", "browse"),
    ("pr", "view"),
    ("pr", "list"),
    ("pr", "status"),
    ("pr", "diff"),
    ("pr", "checks"),
    ("pr", "comment"),
    ("pr", "review"),
    ("pr", "ready"),
    ("pr", "edit"),
    ("pr", "lock"),
    ("pr", "unlock"),
    ("repo", "view"),
    ("repo", "list"),
];

/// Tokens a `gh api` read may contain besides its endpoint. Pairs take the
/// next token as their value; no `=`-joined or clustered spelling is
/// accepted, and nothing that sets a method or a body.
const API_READ_FLAGS: &[&str] = &["--paginate", "--slurp", "-i", "--include", "--silent"];

const API_READ_PAIRS: &[&str] = &["-q", "--jq", "-t", "--template", "-H", "--header"];

/// Endpoints a `gh api` write may target without acknowledgement, as
/// segment patterns after `repos/<owner>/<repo>/`: `N` is a decimal number,
/// `L` a plain label name, anything else a literal segment. The methods each
/// accepts follow. None of these can create, move or delete a git ref.
const SAFE_WRITE_ENDPOINTS: &[(&[&str], &[&str])] = &[
    (&["issues", "N", "comments"], &["POST"]),
    (&["issues", "N", "sub_issues"], &["POST"]),
    (&["issues", "N", "sub_issue"], &["DELETE"]),
    (&["issues", "N", "dependencies", "blocked_by"], &["POST"]),
    (
        &["issues", "N", "dependencies", "blocked_by", "N"],
        &["DELETE"],
    ),
    (&["issues", "comments", "N"], &["PATCH", "DELETE"]),
    (&["pulls", "N", "comments"], &["POST"]),
    (&["pulls", "N", "comments", "N", "replies"], &["POST"]),
    (&["pulls", "comments", "N"], &["PATCH", "DELETE"]),
    (&["pulls", "N", "reviews"], &["POST"]),
    (&["pulls", "N", "reviews", "N"], &["PUT", "PATCH", "DELETE"]),
    (&["pulls", "N", "reviews", "N", "events"], &["POST"]),
    (&["issues", "N", "labels"], &["POST", "PUT", "DELETE"]),
    (&["issues", "N", "labels", "L"], &["DELETE"]),
    (&["issues", "N"], &["PATCH"]),
];

/// Fields an issue PATCH may set; anything else could be a field this list
/// does not anticipate.
const ISSUE_PATCH_FIELDS: &[&str] = &["title", "body", "state", "labels[]", "assignees[]"];

/// The only GraphQL mutations Aethyme supports for review-thread conversations.
/// Keep these queries exact: GraphQL can perform unrelated writes, including
/// ref updates, in the same request.
pub(crate) const REVIEW_THREAD_REPLY_QUERY: &str = "mutation($threadId: ID!, $body: String!) { addPullRequestReviewThreadReply(input: {pullRequestReviewThreadId: $threadId, body: $body}) { comment { id } } }";

pub(crate) const REVIEW_THREAD_RESOLVE_QUERY: &str = "mutation($threadId: ID!) { resolveReviewThread(input: {threadId: $threadId}) { thread { id isResolved } } }";

pub(crate) const REVIEW_THREAD_LOOKUP_QUERY: &str = "query($threadId: ID!) { node(id: $threadId) { ... on PullRequestReviewThread { id pullRequest { number repository { nameWithOwner } } } } }";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReviewThreadRequestKind {
    Lookup,
    Reply,
    Resolve,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ReviewThreadRequest<'a> {
    kind: ReviewThreadRequestKind,
    thread_id: &'a str,
    query_value_index: usize,
    thread_id_value_index: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_dependency_writes_are_exact_and_never_authorize_ref_deletion() {
        let classify = |parts: &[&str]| {
            crate::classify_gh(&parts.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        };
        let add = [
            "api",
            "-X",
            "POST",
            "repos/o/n/issues/12/dependencies/blocked_by",
            "-F",
            "issue_id=345",
        ];
        let remove = [
            "api",
            "-X",
            "DELETE",
            "repos/o/n/issues/12/dependencies/blocked_by/345",
        ];
        assert_eq!(assess_line(&add), Verdict::SafeWrite);
        assert_eq!(assess_line(&remove), Verdict::SafeWrite);
        assert!(matches!(
            assess_line(&[
                "api",
                "-X",
                "POST",
                "repos/o/n/issues/0/dependencies/blocked_by",
                "-F",
                "issue_id=345"
            ]),
            Verdict::Unverifiable(_)
        ));
        assert_eq!(classify(&remove), Some(crate::OperationEffect::Write));
        for field in ["issue_id=0", "issue_id=-1", "issue_id=@file", "other=345"] {
            assert!(matches!(
                assess_line(&[
                    "api",
                    "-X",
                    "POST",
                    "repos/o/n/issues/12/dependencies/blocked_by",
                    "-F",
                    field
                ]),
                Verdict::Unverifiable(_)
            ));
        }
        for path in [
            "repos/o/n/issues/12/dependencies/blocked_by/0",
            "repos/other/n/issues/12/dependencies/blocked_by/345",
            "repos/o/n/git/refs/heads/main",
        ] {
            assert!(!matches!(
                assess_line(&["api", "-X", "DELETE", path]),
                Verdict::SafeWrite
            ));
        }
        assert!(matches!(
            assess_line(&[
                "api",
                "-X",
                "POST",
                "repos/o/n/issues/12/dependencies/blocked_by",
                "-F",
                "issue_id=345",
                "-F",
                "extra=true"
            ]),
            Verdict::Unverifiable(_)
        ));
    }

    #[test]
    fn native_sub_issue_mutations_are_exact_and_cannot_write_refs() {
        let classify = |parts: &[&str]| {
            crate::classify_gh(&parts.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        };
        assert_eq!(
            classify(&[
                "api",
                "-X",
                "DELETE",
                "repos/o/n/issues/12/sub_issue",
                "-F",
                "sub_issue_id=345"
            ]),
            Some(crate::OperationEffect::Write)
        );
        assert_eq!(
            classify(&["api", "-X", "DELETE", "repos/o/n/git/refs/heads/main"]),
            Some(crate::OperationEffect::Destructive)
        );
        assert_eq!(
            classify(&[
                "api",
                "-X",
                "DELETE",
                "repos/o/n/issues/12/sub_issue",
                "-F",
                "sub_issue_id=345",
                "-F",
                "replace_parent=true"
            ]),
            Some(crate::OperationEffect::Destructive)
        );
        for (method, endpoint) in [
            ("POST", "repos/o/n/issues/12/sub_issues"),
            ("DELETE", "repos/o/n/issues/12/sub_issue"),
        ] {
            assert_eq!(
                assess_line(&["api", "-X", method, endpoint, "-F", "sub_issue_id=345"]),
                Verdict::SafeWrite
            );
            for field in [
                "sub_issue_id=0",
                "sub_issue_id=-1",
                "sub_issue_id=@file",
                "other=345",
            ] {
                assert!(matches!(
                    assess_line(&["api", "-X", method, endpoint, "-F", field]),
                    Verdict::Unverifiable(_)
                ));
            }
            assert!(matches!(
                assess_line(&[
                    "api",
                    "-X",
                    method,
                    endpoint,
                    "-F",
                    "sub_issue_id=345",
                    "-F",
                    "replace_parent=true"
                ]),
                Verdict::Unverifiable(_)
            ));
        }
        assert!(matches!(
            assess_line(&[
                "api",
                "-X",
                "POST",
                "repos/other/n/issues/12/sub_issues",
                "-F",
                "sub_issue_id=345"
            ]),
            Verdict::Unverifiable(_)
        ));
        assert!(matches!(
            assess_line(&[
                "api",
                "-X",
                "POST",
                "repos/o/n/git/refs/heads/main",
                "-F",
                "sub_issue_id=345"
            ]),
            Verdict::Unverifiable(_)
        ));
    }

    fn assess_line(line: &[&str]) -> Verdict {
        assess(
            &line
                .iter()
                .map(|token| (*token).to_string())
                .collect::<Vec<_>>(),
            "o/n",
        )
    }

    fn unverifiable_line(line: &[&str]) -> bool {
        matches!(assess_line(line), Verdict::Unverifiable(_))
    }

    fn review_thread_call(query: &str, thread_id: &str, body: Option<&str>) -> Vec<String> {
        let mut args = vec![
            "api".to_string(),
            "--method".to_string(),
            "POST".to_string(),
            "graphql".to_string(),
            "-f".to_string(),
            format!("query={query}"),
            "-f".to_string(),
            format!("threadId={thread_id}"),
        ];
        if let Some(body) = body {
            args.extend(["-f".to_string(), format!("body={body}")]);
        }
        args
    }

    #[test]
    fn only_exact_review_thread_graphql_mutations_are_safe_writes() {
        let lookup = review_thread_call(REVIEW_THREAD_LOOKUP_QUERY, "PRRT_kwDOabc", None);
        let reply = review_thread_call(
            REVIEW_THREAD_REPLY_QUERY,
            "PRRT_kwDOabc",
            Some("Thanks for the review"),
        );
        let resolve = review_thread_call(REVIEW_THREAD_RESOLVE_QUERY, "PRRT_kwDOabc", None);
        assert_eq!(assess(&lookup, "o/n"), Verdict::NoRefWrite);
        assert!(is_review_thread_lookup(&lookup));
        assert!(matches!(assess(&reply, "o/n"), Verdict::SafeWrite));
        assert!(matches!(assess(&resolve, "o/n"), Verdict::SafeWrite));

        for unsafe_call in [
            review_thread_call(
                "mutation { createRef(input: {}) { ref { id } } }",
                "PRRT_kwDOabc",
                None,
            ),
            review_thread_call(REVIEW_THREAD_REPLY_QUERY, "PRRT kwDOabc", Some("reply")),
            review_thread_call(REVIEW_THREAD_REPLY_QUERY, "PRRT_kwDOabc", None),
            review_thread_call(REVIEW_THREAD_RESOLVE_QUERY, "PRRT_kwDOabc", Some("extra")),
        ] {
            assert!(
                matches!(assess(&unsafe_call, "o/n"), Verdict::Unverifiable(_)),
                "unexpectedly accepted {unsafe_call:?}"
            );
        }

        let mut extra_field = reply;
        extra_field.extend(["-f".to_string(), "pullRequestId=PR_kwDOabc".to_string()]);
        assert!(matches!(
            assess(&extra_field, "o/n"),
            Verdict::Unverifiable(_)
        ));
    }

    #[test]
    fn only_the_exact_merge_form_is_assessed() {
        assert_eq!(
            assess_line(&["pr", "merge", "7", "--squash", "-d"]),
            Verdict::PrMerge {
                number: "7".into(),
                deletes_head: true,
                match_head_commit: None,
            }
        );
        assert_eq!(
            assess_line(&["pr", "merge", "--merge", "7"]),
            Verdict::PrMerge {
                number: "7".into(),
                deletes_head: false,
                match_head_commit: None,
            }
        );
        for line in [
            &["pr", "merge", "7", "-sd"][..],
            &["pr", "merge", "7", "--squash", "--delete-branch=true"],
            &["pr", "merge", "7", "--squash", "-d", "-d"],
            &["pr", "merge", "7", "--squash", "--admin"],
            &["pr", "merge", "#7", "--squash"],
            &["pr", "merge", "7", "8", "--squash"],
            &["pr", "merge", "7"],
            &["pr", "merge", "7", "--squash", "--match-head-commit", "ABC"],
            &["pr", "merge", "7", "--squash", "--match-head-commit", "-d"],
            &["pr", "merge", "7", "--squash", "--", "-d"],
        ] {
            assert!(unverifiable_line(line), "{line:?}");
        }
    }

    #[test]
    fn only_the_exact_branch_delete_is_assessed() {
        assert_eq!(
            assess_line(&["api", "-X", "DELETE", "repos/o/n/git/refs/heads/agent/a"]),
            Verdict::DeleteBranch("agent/a".into())
        );
        for line in [
            &["api", "--method", "DELETE", "repos/o/n/git/refs/heads/a"][..],
            &["api", "-XDELETE", "repos/o/n/git/refs/heads/a"],
            &["api", "-X", "delete", "repos/o/n/git/refs/heads/a"],
            &["api", "-X", "DELETE", "/repos/o/n/git/refs/heads/a"],
            &["api", "-X", "DELETE", "repos/o/n/git/refs/heads/a/"],
            &["api", "-X", "DELETE", "repos/o/n/git/refs/heads/a%2Fb"],
            &["api", "-X", "DELETE", "repos/o/n/git/refs/heads/../a"],
            &["api", "-X", "DELETE", "repos/O/N/git/refs/heads/a"],
            &["api", "-X", "DELETE", "repos/x/n/git/refs/heads/a"],
            &["api", "-X", "PATCH", "repos/o/n/git/refs/heads/a"],
            &["api", "repos/o/n/git/refs/heads/a", "-F", "sha=0"],
            &["api", "-X", "GET", "repos/o/n/git/refs/heads/a"],
            &["api", "graphql", "-f", "query={ viewer { login } }"],
            &["api", "repos/o/n", "-H", "X-HTTP-Method-Override: DELETE"],
            &["api", "repos/o/n", "-H", "X-HTTP-Method: DELETE"],
        ] {
            assert!(unverifiable_line(line), "{line:?}");
        }
        assert_eq!(
            assess_line(&["api", "repos/o/n/pulls/1", "--jq", ".head.ref"]),
            Verdict::NoRefWrite
        );
        assert_eq!(
            assess_line(&[
                "api",
                "repos/o/n",
                "-H",
                "Accept: application/vnd.github+json"
            ]),
            Verdict::NoRefWrite
        );
    }

    #[test]
    fn only_exact_comment_review_label_and_issue_writes_are_safe() {
        for line in [
            &[
                "api",
                "-X",
                "POST",
                "repos/o/n/issues/5/comments",
                "-f",
                "body=hi",
            ][..],
            &[
                "api",
                "-X",
                "PATCH",
                "repos/o/n/issues/comments/9",
                "-f",
                "body=x",
            ],
            &["api", "-X", "DELETE", "repos/o/n/issues/comments/9"],
            &[
                "api",
                "-X",
                "POST",
                "repos/o/n/pulls/5/comments",
                "-f",
                "body=x",
            ],
            &[
                "api",
                "-X",
                "POST",
                "repos/o/n/pulls/5/comments/9/replies",
                "-f",
                "body=x",
                "--jq",
                ".id",
            ],
            &[
                "api",
                "-X",
                "PATCH",
                "repos/o/n/pulls/comments/9",
                "-f",
                "body=x",
            ],
            &[
                "api",
                "-X",
                "POST",
                "repos/o/n/pulls/5/reviews",
                "-f",
                "event=COMMENT",
            ],
            &[
                "api",
                "-X",
                "POST",
                "repos/o/n/pulls/5/reviews/3/events",
                "-f",
                "event=APPROVE",
            ],
            &[
                "api",
                "-X",
                "POST",
                "repos/o/n/issues/5/labels",
                "-f",
                "labels[]=bug",
            ],
            &[
                "api",
                "-X",
                "DELETE",
                "repos/o/n/issues/5/labels/needs-review",
            ],
            &[
                "api",
                "-X",
                "PATCH",
                "repos/o/n/issues/5",
                "-f",
                "state=closed",
                "--silent",
            ],
        ] {
            assert_eq!(assess_line(line), Verdict::SafeWrite, "{line:?}");
        }
        for line in [
            &[
                "api",
                "-X",
                "POST",
                "repos/x/n/issues/5/comments",
                "-f",
                "body=x",
            ][..],
            &[
                "api",
                "-X",
                "POST",
                "repos/o/n/issues/five/comments",
                "-f",
                "body=x",
            ],
            &[
                "api",
                "-X",
                "POST",
                "repos/o/n/issues/5/comments/extra",
                "-f",
                "body=x",
            ],
            &[
                "api",
                "-X",
                "POST",
                "repos/o/n/issues/5/comments",
                "--input",
                "body.json",
            ],
            &[
                "api",
                "-X",
                "POST",
                "repos/o/n/issues%2F5/comments",
                "-f",
                "body=x",
            ],
            &[
                "api",
                "-X",
                "POST",
                "-X",
                "POST",
                "repos/o/n/issues/5/comments",
            ],
            &[
                "api",
                "-X",
                "POST",
                "/repos/o/n/issues/5/comments",
                "-f",
                "body=x",
            ],
            &[
                "api",
                "-X",
                "PUT",
                "repos/o/n/issues/5/comments",
                "-f",
                "body=x",
            ],
            &[
                "api",
                "-X",
                "PATCH",
                "repos/o/n/issues/5",
                "-f",
                "milestone=1",
            ],
            &[
                "api",
                "-X",
                "POST",
                "repos/o/n/issues/5/comments",
                "-F",
                "body=@x.md",
            ],
            &["api", "repos/o/n/issues/5/comments", "-f", "body=x"],
            &["api", "-X", "POST", "graphql", "-f", "query=mutation{x}"],
            &[
                "api",
                "-X",
                "POST",
                "repos/o/n/issues/5/comments",
                "-H",
                "Accept: x",
            ],
            &[
                "api",
                "--method",
                "POST",
                "repos/o/n/issues/5/comments",
                "-f",
                "body=x",
            ],
        ] {
            assert!(unverifiable_line(line), "{line:?}");
        }
    }

    #[test]
    fn browsers_bases_updates_and_git_downloads() {
        for line in [
            &["browse"][..],
            &["config", "set", "browser", "x"],
            &["pr", "view", "7", "--web"],
            &["issue", "view", "1", "-w"],
            &["run", "download", "1", "-D", ".git/hooks"],
            &["release", "download", "v1", "--dir=x/.git/hooks"],
            &["run", "download", "1", "-D", "artifacts"],
            &["run", "download", "1", "-Dx"],
            &["release", "download", "v1", "-O", "out.zip"],
            &["release", "download", "v1", "--clobber"],
            &["release", "download", "v1", "--archive=zip"],
            &["run", "download", "1", "extra"],
            &["pr", "edit", "7", "--base=agent/x"],
            &["pr", "edit", "7", "-Bagent/x"],
            &["pr", "edit", "7", "--base", "a", "--base", "b"],
            &["pr", "create", "-fB", "agent/x"],
            &["pr", "create", "--title", "t"],
            &["pr", "create", "--head=x", "--title", "t"],
            &["extension", "install", "o/gh-x"],
            &["extension", "upgrade", "--all"],
            &["gist", "clone", "abc"],
            &["issue", "develop", "1", "--checkout"],
            &["issue", "develop", "1"],
        ] {
            assert!(unverifiable_line(line), "{line:?}");
        }
        assert_eq!(
            assess_line(&["pr", "update-branch", "7"]),
            Verdict::PrUpdateBranch("7".into())
        );
        assert_eq!(
            assess_line(&["pr", "edit", "7", "--base", "agent/x"]),
            Verdict::PrBase("agent/x".into())
        );
        assert_eq!(
            assess_line(&[
                "pr", "create", "-B", "main", "--head", "agent/a", "--title", "t"
            ]),
            Verdict::PrBase("main".into())
        );
        assert_eq!(
            assess_line(&["pr", "edit", "7", "--title", "t"]),
            Verdict::NoRefWrite
        );
        assert_eq!(
            assess_line(&["run", "download", "1", "-n", "logs"]),
            Verdict::DownloadHere
        );
        assert_eq!(
            assess_line(&["release", "download", "v1", "-p", "*.tar.gz"]),
            Verdict::DownloadHere
        );
    }

    #[test]
    fn unknown_commands_and_rewriting_forms_are_unverifiable() {
        for line in [
            &["co", "7"][..],
            &["extension", "exec", "x"],
            &["pr", "close", "7", "-d"],
            &["pr", "update-branch", "7", "--rebase"],
            &["pr", "checkout", "7"],
            &["repo", "sync", "--force"],
            &["repo", "rename", "x"],
            &["pr", "-R", "x", "view"],
            &[],
        ] {
            assert!(unverifiable_line(line), "{line:?}");
        }
        for line in [
            &["pr", "close", "7"][..],
            &["pr", "view", "7"],
            &["issue", "comment", "1", "--body", "x"],
        ] {
            assert_eq!(assess_line(line), Verdict::NoRefWrite, "{line:?}");
        }
    }

    #[test]
    fn closing_or_reopening_a_pull_request_writes_no_ref() {
        for line in [
            &["pr", "close", "5"][..],
            &["pr", "close", "5", "--comment", "superseded by #6"],
            &["pr", "close", "5", "-c", "x"],
            &["pr", "reopen", "5"],
            &["pr", "reopen", "5", "--comment", "x"],
        ] {
            assert_eq!(assess_line(line), Verdict::NoRefWrite, "{line:?}");
        }
        for line in [
            &["pr", "close", "5", "-d"][..],
            &["pr", "close", "5", "--delete-branch"],
            &["pr", "close", "5", "--comment", "x", "-d"],
            &["pr", "close", "5", "--repo", "other/x"],
            &["pr", "close", "abc"],
            &["pr", "close", "agent/a"],
            &["pr", "close", "5", "--comment=x"],
            &["pr", "close", "5", "--comment"],
            &["pr", "close", "5", "-c", "-d"],
            &["pr", "reopen", "5", "--repo", "other/x"],
            &["pr", "reopen", "abc"],
        ] {
            assert!(unverifiable_line(line), "{line:?}");
        }
    }
}
