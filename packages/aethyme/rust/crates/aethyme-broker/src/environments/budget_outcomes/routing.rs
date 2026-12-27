//! Choosing where a repository's outcomes go.

use super::{
    BUDGET_OUTCOME_SOURCE, RepositoryOutcomes, RepositorySink, Route, RuleSink, apply, evaluate,
};
use crate::environments::spec::BudgetOutcomesSpec;

/// `owner/name` from a GitHub remote URL (`https://github.com/o/n(.git)`,
/// `git@github.com:o/n(.git)` or `ssh://git@github.com/o/n(.git)`).
pub fn github_slug(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))
        .or_else(|| url.strip_prefix("git@github.com:"))
        .or_else(|| url.strip_prefix("ssh://git@github.com/"))?;
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let mut parts = rest.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    (parts.next().is_none() && !owner.is_empty() && !name.is_empty())
        .then(|| format!("{owner}/{name}"))
}

/// A declared rule wins; otherwise `issue = true` keeps the direct path;
/// otherwise the repository did not opt in.
pub fn route(spec: &BudgetOutcomesSpec, rules: &[crate::OutcomeRule]) -> Option<Route> {
    if rules
        .iter()
        .any(|rule| rule.source == BUDGET_OUTCOME_SOURCE)
    {
        Some(Route::Rule)
    } else if spec.issue {
        Some(Route::Direct)
    } else {
        None
    }
}

/// Evaluate one repository's budgets and carry out what a sustained breach
/// or a recovery calls for. `Ok(None)` when the repository does not opt in:
/// `[budgets.outcomes]` must be present, with either an
/// `[[automation.outcomes]]` rule for [`BUDGET_OUTCOME_SOURCE`] on the default
/// branch or `issue = true`.
pub fn act_for_repository(
    repo_root: &std::path::Path,
    store: &mut super::super::store::EnvironmentStore,
) -> Result<Option<RepositoryOutcomes>, String> {
    let Some(loaded) = super::super::load_repository_file(repo_root).map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    let file = loaded.value.map_err(|d| d.render())?;
    let Some(spec) = file.budgets.outcomes.clone() else {
        return Ok(None);
    };
    let repo = crate::GitRepo::discover(repo_root).map_err(|e| e.to_string())?;
    let policy = crate::AutomationIssuesPolicy::load_trusted(&repo)?;
    let Some(route) = route(&spec, &policy.outcomes) else {
        return Ok(None);
    };
    let repository = crate::gates::git_origin_fingerprint(&repo);
    let origin = repo.remote_url("origin").unwrap_or_default();
    let slug = github_slug(origin.trim()).ok_or_else(|| {
        format!("origin {origin:?} is not a GitHub repository; budget issues need one")
    })?;
    let timings = store.timings(&repository).map_err(|e| e.to_string())?;
    let footprints = store.footprints(&repository).map_err(|e| e.to_string())?;
    let reports = super::super::budgets::report(&file.budgets, &timings, &footprints);
    let heads = store.metric_heads(&repository).map_err(|e| e.to_string())?;
    let states = store
        .budget_outcomes(&repository)
        .map_err(|e| e.to_string())?;
    let (mut updated, actions) = evaluate(&spec, &reports, &heads, &states);
    let actions = if route == Route::Rule {
        let mut issues = crate::RepositoryIssueSink {
            repo: &repo,
            session: None,
        };
        let mut sink = RuleSink {
            rules: &policy.outcomes,
            repository: Some(slug),
            issues: &mut issues,
            open_broker: Box::new(|| crate::Broker::open(repo_root).map_err(|e| e.to_string())),
            broker: None,
            now_ms: super::super::activity::now_ms(),
        };
        apply(&repository, &spec, actions, &mut updated, &mut sink)
    } else {
        let mut sink = RepositorySink { repo: &repo, slug };
        apply(&repository, &spec, actions, &mut updated, &mut sink)
    };
    for (metric, state) in &updated {
        store
            .set_budget_outcome(&repository, metric, state)
            .map_err(|e| e.to_string())?;
    }
    Ok(Some(RepositoryOutcomes {
        repository,
        windows: updated.len(),
        actions,
    }))
}
