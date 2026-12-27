//! What the provider says about a pull request.

use super::*;

/// Read what the provider says about a pull request right now, read-only.
///
/// `None` means the question could not be answered -- no `gh`, no auth, no such
/// pull request. Callers treat that as "no observation", which makes the tick
/// derive `PullRequestOpened` and re-ask rather than invent a transition, and
/// as "whose pull request this is was not read". An unnecessary review is the
/// documented cost of an unverified signal; a silently skipped one is not.
pub(in super::super) fn read_pull_request_snapshot(
    root: &Path,
    repository: &str,
    pull_request: i64,
) -> Option<crate::ProviderPullRequest> {
    let (owner, name) = repository.split_once('/')?;
    let query = "query AethymeReviewSnapshot($owner:String!,$repository:String!,$number:Int!) {
        repository(owner:$owner,name:$repository) {
            pullRequest(number:$number) {
                headRefOid baseRefName baseRef { name target { oid } }
                isDraft state isCrossRepository
                reviews(first:1,states:[DISMISSED]) { totalCount }
            }
        }
    }";
    let output = std::process::Command::new("gh")
        .current_dir(root)
        .args([
            "api",
            "graphql",
            "-f",
            &format!("query={query}"),
            "-f",
            &format!("owner={owner}"),
            "-f",
            &format!("repository={name}"),
            "-F",
            &format!("number={pull_request}"),
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    if response.get("errors").is_some() {
        return None;
    }
    let json = &response["data"]["repository"]["pullRequest"];
    let head_commit = json["headRefOid"].as_str()?;
    let base_ref = json["baseRefName"].as_str()?;
    let base_commit = json["baseRef"]["target"]["oid"]
        .as_str()
        .filter(|oid| {
            json["baseRef"]["name"].as_str() == Some(base_ref)
                && matches!(oid.len(), 40 | 64)
                && oid
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
        .map(String::from);
    // Dismissal is an event, and a snapshot can only show it as a count that
    // grew since the last look.
    let dismissed_reviews = json["reviews"]["totalCount"].as_i64()?;
    Some(crate::ProviderPullRequest {
        head_commit: head_commit.into(),
        base_ref: base_ref.into(),
        base_commit,
        is_draft: json["isDraft"].as_bool().unwrap_or(false),
        state: json["state"]
            .as_str()
            .unwrap_or("open")
            .to_ascii_lowercase(),
        from_fork: json["isCrossRepository"].as_bool(),
        dismissed_reviews,
        author_association: read_author_association(root, repository, pull_request),
    })
}

/// The author's relationship to the repository, from the provider.
///
/// A separate call because `gh pr view --json` does not expose
/// `authorAssociation`; the REST representation does. Read-only, and a failure
/// answers `None`, which [`crate::first_time_contributor`] reports as unknown.
pub(in super::super) fn read_author_association(
    root: &Path,
    repository: &str,
    pull_request: i64,
) -> Option<String> {
    let output = std::process::Command::new("gh")
        .current_dir(root)
        .args([
            "api",
            &format!("repos/{repository}/pulls/{pull_request}"),
            "--jq",
            ".author_association",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if value.is_empty() || value == "null" {
        return None;
    }
    Some(value.to_ascii_lowercase())
}

/// The change itself -- paths, declarations, head -- from the provider.
///
/// `review run` normally describes the working directory it was invoked in,
/// which is right for an agent reviewing its own branch and impossible for a
/// sweep: a tick visits every open pull request and is standing in none of
/// them. Asking the provider needs no fetch, no checkout, and no local ref, so
/// one tick can route a repository it has never cloned.
/// One pull request's change, as the provider describes it.
pub(in super::super) struct ProviderChange {
    /// Every path in `files`, a rename's source included.
    pub(in super::super) paths: Vec<String>,
    pub(in super::super) classification: crate::CommitClassification,
    pub(in super::super) head: String,
    /// Per-file line counts, which the change classification measures (#584).
    pub(in super::super) files: Vec<crate::ChangedFile>,
    /// Whether `files` is the whole change (`changedFiles` matches).
    pub(in super::super) files_complete: bool,
    /// The provider diff base, whose `.gitattributes` decides generated files.
    /// Review freshness uses the live target from the independent snapshot.
    pub(in super::super) base_commit: Option<String>,
    /// The unified diff; `None` when it could not be read.
    pub(in super::super) diff: Option<Vec<String>>,
}

/// `head` is read first, and the file list and the diff only after it, so
/// neither can be older than the head they are taken for. A caller that grants
/// anything on them reads the head again afterwards: unchanged on both sides
/// means they describe that head.
///
/// `None` when the change or its file list could not be read.
pub(in super::super) fn read_change_from_provider(
    root: &Path,
    repository: &str,
    pull_request: i64,
) -> Option<ProviderChange> {
    let output = std::process::Command::new("gh")
        .current_dir(root)
        .args([
            "pr",
            "view",
            &pull_request.to_string(),
            "--repo",
            repository,
            "--json",
            "commits,headRefOid,baseRefOid,changedFiles",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    let head = json["headRefOid"].as_str()?.to_string();
    let files_read = {
        let (root, repository) = (root.to_path_buf(), repository.to_string());
        spawn("review_run_files_read", move || {
            read_pull_request_files(&root, &repository, pull_request)
        })
    };
    let diff_read = {
        let (root, repository) = (root.to_path_buf(), repository.to_string());
        spawn("review_run_diff_read", move || {
            read_pull_request_diff(&root, &repository, pull_request)
        })
    };
    // Trailers live in the body, and `merge` is oldest-first, so the order the
    // provider returns commits in is the order declarations must be read in.
    let classification = crate::CommitClassification::merge(
        json["commits"]
            .as_array()
            .map(|commits| {
                commits
                    .iter()
                    .map(|commit| {
                        let headline = commit["messageHeadline"].as_str().unwrap_or_default();
                        let body = commit["messageBody"].as_str().unwrap_or_default();
                        crate::parse_classification(&format!("{headline}\n{body}"))
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
    );
    let diff = joined(diff_read).flatten();
    let files = joined(files_read).flatten()?;
    let base_commit = json["baseRefOid"].as_str().map(String::from);
    // The provider caps the file list; a list shorter than the change's own
    // count cannot clear a path-based signal. Distinct names, because a page
    // boundary that moved between two pages can repeat an entry.
    let listed: std::collections::BTreeSet<&str> =
        files.iter().map(|file| file.path.as_str()).collect();
    let files_complete = json["changedFiles"]
        .as_u64()
        .is_some_and(|count| count == listed.len() as u64);
    Some(ProviderChange {
        paths: touched_paths(&files),
        classification,
        head,
        files,
        files_complete,
        base_commit,
        diff,
    })
}

/// Whether `head` has `previous` in its history.
///
/// This is what separates a commit added on top from a head that replaced the
/// old one, and only a repository can answer it. An unknown answer is `false`,
/// which reports `ReplacementCommit`: treating a rewrite as an append would
/// tell a rule that history it already reviewed is still intact when it may not
/// be, and that is the direction that loses a review.
pub(in super::super) fn head_descends_from(root: &Path, previous: &str, head: &str) -> bool {
    if previous.is_empty() || head.is_empty() {
        return false;
    }
    crate::git::git_command()
        .current_dir(root)
        .args(["merge-base", "--is-ancestor", previous, head])
        .output()
        .is_ok_and(|output| output.status.success())
}
