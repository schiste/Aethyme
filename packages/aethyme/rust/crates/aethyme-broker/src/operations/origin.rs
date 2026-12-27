//! Pull request refs and the GitHub origin.

use super::*;

/// The branches a pull request joins, read in one call.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PullRequestRefs {
    pub(super) head: String,
    pub(crate) head_oid: String,
    pub(crate) base: String,
    pub(crate) base_oid: String,
}

/// Read the pull request head and the current base branch tip in one provider
/// observation. GitHub's PullRequest.baseRefOid can retain the original base
/// after the branch advances; the live target comes from baseRef.target.
pub(super) fn gh_pr_refs(
    number: &str,
    cwd: &Path,
    target: &crate::ResolvedGithubTarget,
) -> Result<PullRequestRefs, String> {
    let (owner, repository) = target
        .display_slug
        .split_once('/')
        .ok_or("invalid GitHub repository")?;
    let query = "query($owner:String!,$repository:String!,$number:Int!) {
        repository(owner:$owner,name:$repository) {
            pullRequest(number:$number) {
                headRefName headRefOid baseRefName
                baseRef { name target { oid } }
            }
        }
    }";
    let mut command = provider_command(OperationProvider::Github);
    command
        .args([
            "api",
            "graphql",
            "--hostname",
            "github.com",
            "-f",
            &format!("query={query}"),
            "-f",
            &format!("owner={owner}"),
            "-f",
            &format!("repository={repository}"),
            "-F",
            &format!("number={number}"),
        ])
        .current_dir(cwd)
        .env("GH_REPO", &target.display_slug);
    let output = output_within(
        command,
        AdmissionDeadline::start_with_budget(Some(Duration::from_secs(10))),
        &target.display_slug,
        "reading pull request refs",
        None,
    )
    .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "pull request #{number} ref lookup failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("pull request #{number} ref lookup returned no JSON: {error}"))?;
    let pr = &value["data"]["repository"]["pullRequest"];
    let head = pr["headRefName"].as_str().unwrap_or_default();
    let head_oid = pr["headRefOid"].as_str().unwrap_or_default();
    let base = pr["baseRefName"].as_str().unwrap_or_default();
    let base_oid = pr["baseRef"]["target"]["oid"].as_str().unwrap_or_default();
    let full_oid = |oid: &str| {
        matches!(oid.len(), 40 | 64)
            && oid
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    };
    if value.get("errors").is_some()
        || head.is_empty()
        || base.is_empty()
        || pr["baseRef"]["name"].as_str() != Some(base)
        || !full_oid(head_oid)
        || !full_oid(base_oid)
    {
        return Err(format!(
            "pull request #{number} ref lookup did not prove the head and current base commits"
        ));
    }
    Ok(PullRequestRefs {
        head: head.into(),
        head_oid: head_oid.into(),
        base: base.into(),
        base_oid: base_oid.into(),
    })
}

/// The `--repo` target, required to be this checkout's `origin` on
/// github.com with no `GH_HOST` pointing gh elsewhere.
pub(super) fn verify_github_origin<'t>(
    cwd: &Path,
    github_target: Option<&'t crate::ResolvedGithubTarget>,
) -> Result<&'t crate::ResolvedGithubTarget, String> {
    let target = github_target.ok_or("no --repo target")?;
    if let Some(host) = std::env::var_os("GH_HOST")
        && !host.to_string_lossy().eq_ignore_ascii_case("github.com")
    {
        return Err(format!(
            "GH_HOST={} points gh at another host",
            host.to_string_lossy()
        ));
    }
    match canonical_local_repository(cwd, None) {
        Ok(Some(origin)) if origin.eq_ignore_ascii_case(&target.coordination_key) => Ok(target),
        Ok(Some(origin)) => Err(format!(
            "--repo {} is not this checkout's origin ({origin})",
            target.display_slug
        )),
        _ => Err(format!(
            "cannot verify that --repo {} is this checkout's origin",
            target.display_slug
        )),
    }
}

/// Positional arguments of a Git subcommand, skipping options and the values
/// of the options that take one as a separate argument.
pub(super) fn git_positionals(args: &[String]) -> Vec<&str> {
    let mut positionals = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            positionals.extend(iter.map(String::as_str));
            break;
        }
        if matches!(
            arg.as_str(),
            "-o" | "--push-option" | "--repo" | "--receive-pack" | "--exec"
        ) {
            iter.next();
            continue;
        }
        if !arg.starts_with('-') {
            positionals.push(arg.as_str());
        }
    }
    positionals
}
