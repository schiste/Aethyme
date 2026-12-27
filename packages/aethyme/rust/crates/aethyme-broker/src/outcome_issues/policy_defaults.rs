//! The default policy and which outcome sources are valid.

use super::*;

/// The hidden marker that makes an issue the one for `fingerprint`.
pub fn outcome_marker(fingerprint: &str) -> String {
    format!("<!-- aethyme-outcome:{fingerprint} -->")
}

impl Default for AutomationIssuesPolicy {
    fn default() -> Self {
        Self {
            allow: false,
            labels: Vec::new(),
            per_day: DEFAULT_ISSUES_PER_DAY,
            comment_interval_minutes: DEFAULT_COMMENT_INTERVAL_MINUTES,
            outcomes: Vec::new(),
        }
    }
}

/// `<kind>:<name>`, at most 64 characters, each part lowercase ASCII
/// letters, digits, `.`, `_` or `-`. The bound keeps the note sender
/// `automation:<kind>.<name>` within its own limit.
pub fn valid_outcome_source(source: &str) -> bool {
    let part = |text: &str| {
        (1..=64).contains(&text.len())
            && text.chars().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-')
            })
    };
    source.len() <= 64
        && source
            .split_once(':')
            .is_some_and(|(kind, name)| part(kind) && part(name))
}

pub(super) fn outcome_rules(tables: Vec<OutcomeRuleTable>) -> Result<Vec<OutcomeRule>, String> {
    let mut rules: Vec<OutcomeRule> = Vec::with_capacity(tables.len());
    for table in tables {
        if !valid_outcome_source(&table.source) {
            return Err(format!(
                "[[automation.outcomes]] source = {:?} is invalid; expected <kind>:<name> in lowercase letters, digits, '.', '_' or '-'",
                table.source
            ));
        }
        if rules.iter().any(|rule| rule.source == table.source) {
            return Err(format!(
                "[[automation.outcomes]] source = {:?} is declared twice",
                table.source
            ));
        }
        if let Some(path) = table
            .paths
            .iter()
            .find(|path| path.trim().is_empty() || path.starts_with('/'))
        {
            return Err(format!(
                "[[automation.outcomes]] {}: path {path:?} must be a non-empty repository-relative glob",
                table.source
            ));
        }
        rules.push(OutcomeRule {
            source: table.source,
            issue: table.issue.unwrap_or(true),
            labels: table.labels,
            notify_owners: table.notify_owners.unwrap_or(false),
            paths: table.paths,
        });
    }
    Ok(rules)
}
