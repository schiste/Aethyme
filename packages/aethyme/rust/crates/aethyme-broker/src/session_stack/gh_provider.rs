//! The provider reads `gh` answers for the stacking lanes.

use super::*;

impl PullRequestReader for GhCliPullRequestReader {
    fn pull_requests_with_head(
        &self,
        repository: &str,
        branch: &str,
    ) -> Result<Vec<PullRequestFact>, String> {
        let stdout = Self::run(&Self::list(
            repository,
            ["--head", branch],
            "all",
            HEAD_LISTING_LIMIT,
        ))?;
        let prs = parse_pull_request_facts(&stdout)?;
        if prs.len() >= HEAD_LISTING_LIMIT {
            return Err(format!(
                "the pull requests with head {branch} reached the {HEAD_LISTING_LIMIT}-item \
                 listing limit, so the listing may be incomplete"
            ));
        }
        Ok(prs
            .into_iter()
            .filter(|pr| pr.head_branch == branch)
            .collect())
    }

    fn open_pull_requests_with_base(
        &self,
        repository: &str,
        branch: &str,
    ) -> Result<Vec<PullRequestFact>, String> {
        let stdout = Self::run(&Self::list(
            repository,
            ["--base", branch],
            "open",
            BASE_LISTING_LIMIT,
        ))?;
        let prs = parse_pull_request_facts(&stdout)?;
        if prs.len() >= BASE_LISTING_LIMIT {
            return Err(format!(
                "the open pull requests based on {branch} reached the {BASE_LISTING_LIMIT}-item \
                 listing limit, so the listing may be incomplete"
            ));
        }
        Ok(prs
            .into_iter()
            .filter(|pr| pr.base_branch == branch && pr.state == PullRequestState::Open)
            .collect())
    }

    fn pull_request(&self, repository: &str, number: i64) -> Result<PullRequestFact, String> {
        let args: Vec<String> = [
            "pr",
            "view",
            &number.to_string(),
            "--repo",
            repository,
            "--json",
            PR_FIELDS,
        ]
        .iter()
        .map(|arg| (*arg).to_string())
        .collect();
        parse_pull_request_facts(&Self::run(&args)?)?
            .into_iter()
            .next()
            .ok_or_else(|| format!("pull request #{number} was not returned"))
    }
}
