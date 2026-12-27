//! Reading the committed publication policy.

use super::*;

pub(crate) fn ship_operation_failure(
    phase: &'static str,
    report: &CoordinatedOperationReport,
) -> BrokerOpError {
    if report.operation.status == crate::OperationStatus::OutcomeUnknown {
        BrokerOpError::CoordinatedOperationBlocked {
            repository: report.operation.repository.clone(),
            operation_id: report.operation.id,
            recovery: UnknownOutcomeRecovery::from_operation(&report.operation),
        }
    } else {
        BrokerOpError::ShipOperationFailed {
            phase,
            operation_id: report.operation.id,
            status: report.operation.status.as_str(),
        }
    }
}

pub(crate) fn publication_policy_at(
    broker: &Broker,
    policy_source_commit: &str,
) -> Result<ShipPublicationPolicy, BrokerOpError> {
    if broker
        .repo_handle()
        .resolve_ref(policy_source_commit)
        .is_none()
    {
        return Err(BrokerOpError::ShipPlanUnavailable {
            what: "trusted publication policy",
            reason: format!(
                "the remote default SHA {policy_source_commit} is not available locally; fetch it before planning publication"
            ),
        });
    }
    let Some(text) = broker
        .repo_handle()
        .config_toml_at_commit(policy_source_commit, "config")?
    else {
        return Ok(ShipPublicationPolicy::default());
    };
    ShipPublicationPolicy::from_config_text(&text)
}

impl ShipPublicationPolicy {
    /// The same parser used by ordinary committed publication policy.
    pub fn from_config_text(text: &str) -> Result<Self, BrokerOpError> {
        let value =
            text.parse::<toml::Value>()
                .map_err(|error| BrokerOpError::ShipPublicationPolicy {
                    reason: format!("committed .aethyme/config.toml is invalid: {error}"),
                    remediation: "fix and submit the committed publication policy".into(),
                })?;
        let Some(publication) = value.get("publication") else {
            return Ok(ShipPublicationPolicy::default());
        };
        let policy: ShipPublicationPolicy = publication.clone().try_into().map_err(|error| {
            BrokerOpError::ShipPublicationPolicy {
                reason: format!("committed [publication] policy is invalid: {error}"),
                remediation: "fix and submit the committed publication policy".into(),
            }
        })?;
        if policy.schema_version != PUBLICATION_POLICY_SCHEMA_VERSION {
            return Err(BrokerOpError::ShipPublicationPolicy {
                reason: format!(
                    "publication policy schema {} is unsupported; expected {}",
                    policy.schema_version, PUBLICATION_POLICY_SCHEMA_VERSION
                ),
                remediation: "upgrade Aethyme or use a supported committed policy schema".into(),
            });
        }
        Ok(policy)
    }
}
