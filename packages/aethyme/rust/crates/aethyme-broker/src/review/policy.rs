//! Loading and validating the review policy.

use super::*;

impl Default for ReviewPolicy {
    fn default() -> Self {
        Self {
            schema_version: REVIEW_POLICY_SCHEMA_VERSION,
            enabled: false,
            provider: ReviewProvider::Github,
            evidence_adapter: ReviewEvidenceAdapter::GithubApproval,
            required_approvals: 1,
            evidence_check_name: None,
            evidence_app_slug: None,
            unlock_adapter: ValidationUnlockAdapter::GithubLabel,
            unlock_label: "aethyme-validation-ready".into(),
            workflow: None,
            run_on_push: false,
            run_on_push_budget_secs: DEFAULT_RUN_ON_PUSH_BUDGET_SECS,
        }
    }
}

impl ReviewPolicy {
    pub fn load(root: &Path) -> Result<Self, BrokerOpError> {
        // `.aethyme/config.toml`, `.yaml` or `.yml` (#1223), as TOML text.
        let text = match aethyme_config::read_config_toml(
            &root.join(aethyme_config::CONFIG_DIR),
            "config",
        ) {
            Ok(Some((_, text))) => text,
            Ok(None) => return Ok(Self::default()),
            Err(error) => {
                return Err(BrokerOpError::ReviewLifecycle {
                    reason: error.to_string(),
                });
            }
        };
        Self::from_config_text(&text)
    }

    /// Reuse the same strict policy parser for verified committed configuration.
    pub fn from_config_text(text: &str) -> Result<Self, BrokerOpError> {
        let value =
            text.parse::<toml::Value>()
                .map_err(|error| BrokerOpError::ReviewLifecycle {
                    reason: format!("invalid .aethyme/config.toml: {error}"),
                })?;
        let Some(review) = value.get("review") else {
            return Ok(Self::default());
        };
        let Some(review) = review.as_table() else {
            return Err(BrokerOpError::ReviewLifecycle {
                reason: "[review] must be a table".to_string(),
            });
        };

        // `[review]` is a shared namespace, and this policy owns only its
        // scalar keys. `[review.trigger]`, `[review.routing]`,
        // `[review.reporting]` and `[review.projection]` are four other
        // policies, each with its own loader and its own schema version.
        //
        // `deny_unknown_fields` is still wanted -- a misspelled `unlock_labl`
        // must fail rather than silently take the default -- but it has to
        // judge only the keys this struct is the owner of. Until 2026-09-12
        // it judged the whole namespace, and the first repository to configure
        // review routing could not `broker submit` at all: every submission
        // died on ``unknown field `projection```, naming a table this policy
        // has nothing to do with and cannot be configured out of.
        //
        // Dropping sub-tables rather than listing the four siblings by name is
        // deliberate: a fifth policy under `[review]` must not have to come
        // back and edit this function to be loadable.
        let scalars: toml::value::Table = review
            .iter()
            .filter(|(_, value)| !value.is_table())
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        let policy: Self = toml::Value::Table(scalars).try_into().map_err(|error| {
            BrokerOpError::ReviewLifecycle {
                reason: format!("invalid [review] policy: {error}"),
            }
        })?;
        policy.validate()?;
        Ok(policy)
    }

    pub(super) fn validate(&self) -> Result<(), BrokerOpError> {
        if self.schema_version != REVIEW_POLICY_SCHEMA_VERSION {
            return Err(BrokerOpError::ReviewLifecycle {
                reason: format!(
                    "unsupported review policy schema {}; expected {}",
                    self.schema_version, REVIEW_POLICY_SCHEMA_VERSION
                ),
            });
        }
        if !(1..=600).contains(&self.run_on_push_budget_secs) {
            return Err(BrokerOpError::ReviewLifecycle {
                reason: format!(
                    "review.run_on_push_budget_secs must be between 1 and 600, got {}",
                    self.run_on_push_budget_secs
                ),
            });
        }
        match self.evidence_adapter {
            ReviewEvidenceAdapter::GithubApproval => {
                if self.required_approvals != 1 {
                    return Err(BrokerOpError::ReviewLifecycle {
                        reason: "the github_approval evidence adapter requires review.required_approvals = 1; do not approximate distinct-reviewer evidence"
                            .into(),
                    });
                }
                if self.evidence_check_name.is_some() || self.evidence_app_slug.is_some() {
                    return Err(BrokerOpError::ReviewLifecycle {
                        reason: "review.evidence_check_name and review.evidence_app_slug are valid only with github_check_run evidence"
                            .into(),
                    });
                }
            }
            ReviewEvidenceAdapter::GithubCheckRun => {
                if self.required_approvals != 0 {
                    return Err(BrokerOpError::ReviewLifecycle {
                        reason: "the github_check_run evidence adapter requires review.required_approvals = 0"
                            .into(),
                    });
                }
                validate_policy_token(
                    "review.evidence_check_name",
                    self.evidence_check_name.as_deref(),
                )?;
                validate_policy_token(
                    "review.evidence_app_slug",
                    self.evidence_app_slug.as_deref(),
                )?;
            }
        }
        if self.unlock_label.is_empty()
            || self.unlock_label.len() > 100
            || self.unlock_label.chars().any(char::is_control)
        {
            return Err(BrokerOpError::ReviewLifecycle {
                reason: "review.unlock_label must contain 1..=100 non-control characters".into(),
            });
        }
        match self.unlock_adapter {
            ValidationUnlockAdapter::GithubLabel if self.workflow.is_some() => {
                Err(BrokerOpError::ReviewLifecycle {
                    reason: "review.workflow is not valid with github_label unlock".into(),
                })
            }
            ValidationUnlockAdapter::GithubWorkflow
                if self.workflow.as_deref().is_none_or(str::is_empty) =>
            {
                Err(BrokerOpError::ReviewLifecycle {
                    reason: "github_workflow unlock requires review.workflow".into(),
                })
            }
            _ => Ok(()),
        }
    }
}
