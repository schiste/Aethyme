//! Validating the trigger policy.

use super::*;

impl ReviewTriggerPolicy {
    pub(super) fn validate(&self, path: &str) -> Result<(), ReviewTriggerError> {
        if self.schema_version > REVIEW_TRIGGER_SCHEMA_VERSION {
            return Err(ReviewTriggerError::UnsupportedSchema {
                path: path.to_string(),
                found: self.schema_version,
                supported: REVIEW_TRIGGER_SCHEMA_VERSION,
            });
        }
        // Every template is checked, used or not: a typo in one waiting for a
        // rule must not surface only on the day a rule starts using it.
        for (name, template) in &self.comment_templates {
            if let Err(reason) = crate::rule_comments::template_variables(&template.body) {
                return Err(ReviewTriggerError::InvalidCommentTemplate {
                    path: path.to_string(),
                    name: name.clone(),
                    reason,
                });
            }
        }
        let mut comment_keys = BTreeSet::new();
        for (index, rule) in self.rule.iter().enumerate() {
            if let Some(comment) = &rule.comment {
                let invalid = |reason: String| ReviewTriggerError::InvalidRule {
                    path: path.to_string(),
                    index,
                    reason,
                };
                if !self.comment_templates.contains_key(&comment.template) {
                    return Err(invalid(format!(
                        "comment template `{}` is not defined; add `[review.comments.{}]`",
                        comment.template, comment.template
                    )));
                }
                if !crate::rule_comments::valid_key(&comment.key) {
                    return Err(invalid(format!(
                        "comment key `{}` must be 1-64 lowercase letters, digits or `-`, \
                         starting with a letter or digit",
                        comment.key
                    )));
                }
                // One comment per key and pull request: two rules sharing a key
                // would overwrite each other on every tick.
                if !comment_keys.insert(comment.key.clone()) {
                    return Err(invalid(format!(
                        "comment key `{}` is already used by another rule",
                        comment.key
                    )));
                }
            }
            if rule.require.is_empty()
                && rule.waive.is_empty()
                && rule.labels.is_empty()
                && rule.comment.is_none()
            {
                return Err(ReviewTriggerError::RuleRequiresNothing {
                    path: path.to_string(),
                    index,
                });
            }
            if let Err(reason) = rule.validate_classification_terms() {
                return Err(ReviewTriggerError::InvalidRule {
                    path: path.to_string(),
                    index,
                    reason,
                });
            }
            // A rule may only wait for something a tick can report. The
            // spelling parses either way, so without this the rule sits in the
            // file looking configured and never fires once -- the most
            // expensive kind of wrong, because nothing ever says so.
            for trigger in &rule.on {
                if !trigger.is_observable() {
                    return Err(ReviewTriggerError::RuleWaitsForever {
                        path: path.to_string(),
                        index,
                        trigger: trigger.as_str(),
                    });
                }
            }
        }
        Ok(())
    }

    pub(crate) fn schedule_for(&self, review_type: &str) -> &ReviewSchedule {
        self.schedule
            .get(review_type)
            .unwrap_or(&self.default_schedule)
    }
}

/// Match one repository-relative path against a pattern.
///
/// A deliberately small glob: `*` spans one segment, `**` spans any number, and
/// everything else is literal. Enough for `crates/*/src/auth/**` and
/// `.github/workflows/**`, and small enough that an operator can predict it
/// without consulting a reference -- which matters more here than expressiveness,
/// because a pattern that silently fails to match quietly removes a review.
pub(crate) fn path_matches(pattern: &str, path: &str) -> bool {
    fn matches(pattern: &[&str], path: &[&str]) -> bool {
        match pattern.split_first() {
            None => path.is_empty(),
            Some((&"**", rest)) => {
                // `**` is allowed to match nothing, so try every split.
                (0..=path.len()).any(|take| matches(rest, &path[take..]))
            }
            Some((&segment, rest)) => match path.split_first() {
                Some((&head, tail)) if segment == "*" || segment == head => matches(rest, tail),
                _ => false,
            },
        }
    }
    matches(
        &pattern
            .split('/')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>(),
        &path
            .split('/')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>(),
    )
}
