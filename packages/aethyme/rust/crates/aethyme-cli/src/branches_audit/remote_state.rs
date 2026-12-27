//! Remote tips and merged pull requests.

use super::*;

pub(super) fn remote_state(repo: &Path, remote: &str) -> Result<RemoteState, String> {
    let mut heads = BTreeMap::new();
    let mut default_branch = None;
    let (source, warning) = match git(
        repo,
        &["ls-remote", "--symref", remote, "HEAD", "refs/heads/*"],
    ) {
        Ok(listing) => {
            for line in listing.lines() {
                if let Some(symref) = line.strip_prefix("ref: ") {
                    if let Some((target, "HEAD")) = symref.split_once('\t') {
                        default_branch = target.strip_prefix("refs/heads/").map(str::to_string);
                    }
                } else if let Some((sha, name)) = line.split_once('\t')
                    && let Some(branch) = name.strip_prefix("refs/heads/")
                {
                    heads.insert(branch.to_string(), sha.to_string());
                }
            }
            (format!("git ls-remote {remote}"), None)
        }
        Err(error) => {
            let prefix = format!("refs/remotes/{remote}/");
            let listing = git(
                repo,
                &[
                    "for-each-ref",
                    "--format=%(refname)%00%(objectname)",
                    &prefix,
                ],
            )?;
            for line in listing.lines() {
                if let Some((name, sha)) = line.split_once('\0')
                    && let Some(branch) = name.strip_prefix(&prefix)
                    && branch != "HEAD"
                {
                    heads.insert(branch.to_string(), sha.to_string());
                }
            }
            default_branch = git(
                repo,
                &[
                    "symbolic-ref",
                    "--short",
                    &format!("refs/remotes/{remote}/HEAD"),
                ],
            )
            .ok()
            .and_then(|target| {
                target
                    .trim()
                    .strip_prefix(&format!("{remote}/"))
                    .map(str::to_string)
            });
            (
                format!("remote-tracking refs refs/remotes/{remote}/* (may be stale)"),
                Some(format!(
                    "ls-remote failed, so remote tips may be stale: {error}"
                )),
            )
        }
    };
    if default_branch.is_none() {
        default_branch = ["main", "master"]
            .into_iter()
            .find(|name| heads.contains_key(*name))
            .map(str::to_string);
    }
    let unique: BTreeSet<&String> = heads.values().collect();
    let (present, missing_locally): (Vec<String>, Vec<String>) = unique
        .into_iter()
        .cloned()
        .partition(|sha| commit_present(repo, sha));
    Ok(RemoteState {
        source,
        warning,
        default_branch,
        heads,
        present,
        missing_locally,
    })
}

/// `owner/name` when the remote's configured URL is a GitHub URL.
pub(super) fn github_slug(repo: &Path, remote: &str) -> Option<String> {
    // The raw configured URL, before any `insteadOf` rewriting.
    let url = git(repo, &["config", "--get", &format!("remote.{remote}.url")]).ok()?;
    let url = url.trim();
    let rest = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))
        .or_else(|| url.strip_prefix("git@github.com:"))
        .or_else(|| url.strip_prefix("ssh://git@github.com/"))?;
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let mut parts = rest.split('/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(owner), Some(name), None) if !owner.is_empty() && !name.is_empty() => {
            Some(format!("{owner}/{name}"))
        }
        _ => None,
    }
}

pub(super) fn merged_prs(slug: &str, branch: &str) -> Result<Vec<MergedPr>, String> {
    let output = Command::new("gh")
        .args([
            "pr",
            "list",
            "-R",
            slug,
            "--head",
            branch,
            "--state",
            "merged",
            "--limit",
            "10",
            "--json",
            "number,url,mergedAt,headRefOid,mergeCommit",
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("could not run gh: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "gh pr list failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let parsed: Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("gh pr list returned invalid JSON: {error}"))?;
    Ok(parsed
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    Some(MergedPr {
                        number: item["number"].as_u64()?,
                        url: item["url"].as_str().unwrap_or_default().to_string(),
                        merged_at: item["mergedAt"].as_str().unwrap_or_default().to_string(),
                        head: item["headRefOid"].as_str()?.to_string(),
                        merge_commit: item["mergeCommit"]["oid"].as_str().map(str::to_string),
                    })
                })
                .collect()
        })
        .unwrap_or_default())
}
