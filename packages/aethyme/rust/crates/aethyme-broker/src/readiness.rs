//! Typed repository-readiness model.
//!
//! Classification is pure: inspection gathers facts separately, then this
//! module deterministically projects them into a stable report.

use crate::init::{CertificationFacts, CheckStatus, certification_facts};
use crate::store::BrokerStore;
use crate::{
    BROKER_DB_RELPATH, CANONICAL_REPOSITORY_MARKER_PATH, GraphAuthority, GraphIntegrityPolicy,
    HostResourceCoordinator, LOCAL_REPOSITORY_MARKER_PATH, REPOSITORY_SCHEMA_VERSION,
    RepositoryContract, default_host_resource_db_path, load_gates,
};
use aethyme_engine::store::redb::graph_store::GraphStore;
use aethyme_graph_storage::{GraphAuthorityManifest, read_engine_version};
use std::io::ErrorKind;
use std::path::Path;

mod coordination;
mod deployment;
mod dimension_names;
mod graph;
mod inspect;
mod mode;
mod parts;
mod probes;
mod render;
mod report;
mod state_names;
mod validation;

use coordination::agent_context_dimension;
use coordination::coordination_dimension;
use deployment::deployment_dimension;
use deployment::undeployed_report;
use graph::graph_dimension;
use graph::upgrade_dimension;
pub use inspect::inspect_repository_readiness;
use mode::classify_operating_mode;
use mode::operating_mode_rank;
use parts::action;
use parts::check;
use parts::dimension_with;
use parts::evidence;
use probes::inspect_broker_state;
use probes::inspect_gates;
use probes::inspect_preparation;
pub use render::render_readiness_json;
pub use render::render_readiness_text;
use validation::parallel_dimension;
use validation::validation_dimension;

pub const READINESS_SCHEMA_VERSION: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadinessState {
    Ready,
    Limited,
    NotReady,
    Unknown,
    NotApplicable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryOperatingMode {
    Undeployed,
    ConflictOnly,
    AgentReady,
    ParallelReady,
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryReadinessMode {
    Canonical,
    LocalOnly,
    Absent,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize, serde::Serialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum ReadinessDimensionId {
    RepositoryDeployment,
    Coordination,
    AgentContext,
    Validation,
    ParallelExecution,
    GraphAvailability,
    UpgradeCompatibility,
}

impl ReadinessDimensionId {
    pub const ORDERED: [Self; 7] = [
        Self::RepositoryDeployment,
        Self::Coordination,
        Self::AgentContext,
        Self::Validation,
        Self::ParallelExecution,
        Self::GraphAvailability,
        Self::UpgradeCompatibility,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct ReadinessEvidence {
    pub id: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct ReadinessAction {
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct ReadinessDimension {
    pub id: ReadinessDimensionId,
    pub state: ReadinessState,
    pub summary: String,
    pub evidence: Vec<ReadinessEvidence>,
    pub remediation: Vec<ReadinessAction>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct ReadinessFinding {
    pub dimension: ReadinessDimensionId,
    pub state: ReadinessState,
    pub summary: String,
    pub remediation: Vec<ReadinessAction>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct ReadinessReport {
    pub schema_version: u32,
    pub repository_mode: RepositoryReadinessMode,
    pub operating_mode: RepositoryOperatingMode,
    pub source_head: Option<String>,
    pub deployment_digest: Option<String>,
    pub dimensions: Vec<ReadinessDimension>,
    pub blockers: Vec<ReadinessFinding>,
    pub warnings: Vec<ReadinessFinding>,
    pub maintainer_history_state: String,
    pub maintainer_history_reason: Option<String>,
    pub maintainer_advisories: Vec<crate::MaintainerRecommendation>,
}

#[derive(Debug)]
enum BrokerStateInspection {
    Missing,
    Ready {
        live_sessions: usize,
        maintainer_history_state: &'static str,
        maintainer_history_reason: Option<String>,
        maintainer_advisories: Vec<crate::MaintainerRecommendation>,
    },
    Invalid(String),
    Inaccessible(String),
}

#[derive(Debug)]
enum GateInspection {
    Missing,
    Draft { total: usize },
    Ready { total: usize, cheap: usize },
    Invalid(String),
}

#[derive(Debug)]
enum PreparationInspection {
    Missing,
    Ready { steps: usize, hook_steps: usize },
    Invalid(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(root: &Path, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(root)
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn repository() -> tempfile::TempDir {
        let repo = tempfile::tempdir().unwrap();
        git(repo.path(), &["init", "-q"]);
        git(repo.path(), &["config", "user.name", "Test"]);
        git(repo.path(), &["config", "user.email", "test@example.com"]);
        std::fs::write(repo.path().join("README.md"), "fixture\n").unwrap();
        git(repo.path(), &["add", "README.md"]);
        git(repo.path(), &["commit", "-qm", "test: fixture"]);
        repo
    }

    fn dimension_by_id(report: &ReadinessReport, id: ReadinessDimensionId) -> &ReadinessDimension {
        report
            .dimensions
            .iter()
            .find(|dimension| dimension.id == id)
            .unwrap()
    }

    fn dimension(id: ReadinessDimensionId, state: ReadinessState) -> ReadinessDimension {
        ReadinessDimension {
            id,
            state,
            summary: format!("{id:?}"),
            evidence: Vec::new(),
            remediation: Vec::new(),
        }
    }

    fn dimensions(default: ReadinessState) -> Vec<ReadinessDimension> {
        ReadinessDimensionId::ORDERED
            .into_iter()
            .map(|id| dimension(id, default))
            .collect()
    }

    #[test]
    fn operating_modes_follow_agent_and_parallel_requirements() {
        let absent = ReadinessReport::from_dimensions(
            RepositoryReadinessMode::Absent,
            None,
            None,
            dimensions(ReadinessState::Unknown),
        );
        assert_eq!(absent.operating_mode, RepositoryOperatingMode::Undeployed);

        let mut initialized = dimensions(ReadinessState::Unknown);
        initialized
            .iter_mut()
            .find(|item| item.id == ReadinessDimensionId::Coordination)
            .unwrap()
            .state = ReadinessState::Ready;
        let initialized = ReadinessReport::from_dimensions(
            RepositoryReadinessMode::Absent,
            None,
            None,
            initialized,
        );
        assert_eq!(
            initialized.operating_mode,
            RepositoryOperatingMode::ConflictOnly
        );

        let mut agent = dimensions(ReadinessState::Limited);
        for id in [
            ReadinessDimensionId::RepositoryDeployment,
            ReadinessDimensionId::AgentContext,
            ReadinessDimensionId::Validation,
            ReadinessDimensionId::UpgradeCompatibility,
        ] {
            agent.iter_mut().find(|item| item.id == id).unwrap().state = ReadinessState::Ready;
        }
        let agent =
            ReadinessReport::from_dimensions(RepositoryReadinessMode::Canonical, None, None, agent);
        assert_eq!(agent.operating_mode, RepositoryOperatingMode::AgentReady);
        assert!(agent.meets(RepositoryOperatingMode::ConflictOnly));
        assert!(!agent.meets(RepositoryOperatingMode::ParallelReady));

        let parallel = ReadinessReport::from_dimensions(
            RepositoryReadinessMode::Canonical,
            None,
            None,
            dimensions(ReadinessState::Ready),
        );
        assert_eq!(
            parallel.operating_mode,
            RepositoryOperatingMode::ParallelReady
        );
    }

    #[test]
    fn shared_text_renderer_is_compact_and_excludes_optional_graph_actions() {
        let report = ReadinessReport::from_dimensions(
            RepositoryReadinessMode::Canonical,
            None,
            None,
            vec![
                dimension(
                    ReadinessDimensionId::RepositoryDeployment,
                    ReadinessState::Ready,
                ),
                dimension(ReadinessDimensionId::Coordination, ReadinessState::Ready),
                ReadinessDimension {
                    id: ReadinessDimensionId::AgentContext,
                    state: ReadinessState::NotReady,
                    summary: "agent context missing".into(),
                    evidence: Vec::new(),
                    remediation: vec![action(
                        "Deploy the generated agent protocol",
                        Some("aethyme deploy --repo ."),
                    )],
                },
                dimension(ReadinessDimensionId::Validation, ReadinessState::Limited),
                dimension(
                    ReadinessDimensionId::ParallelExecution,
                    ReadinessState::NotReady,
                ),
                ReadinessDimension {
                    id: ReadinessDimensionId::GraphAvailability,
                    state: ReadinessState::NotApplicable,
                    summary: "disabled".into(),
                    evidence: Vec::new(),
                    remediation: vec![action("Optional graph action", None)],
                },
                dimension(
                    ReadinessDimensionId::UpgradeCompatibility,
                    ReadinessState::Ready,
                ),
            ],
        );
        let text = render_readiness_text(&report);
        assert!(text.starts_with("Operating mode: conflict_only\n"));
        assert!(text.contains("Agent context: not ready\n"));
        assert!(text.contains("Graph: disabled by repository policy; no action required.\n"));
        assert!(text.contains("- Deploy the generated agent protocol: `aethyme deploy --repo .`"));
        assert!(!text.contains("Optional graph action"));
        assert_eq!(
            serde_json::from_str::<ReadinessReport>(&render_readiness_json(&report).unwrap())
                .unwrap(),
            report
        );
    }

    #[test]
    fn dimensions_findings_and_json_order_are_stable() {
        let report = ReadinessReport::from_dimensions(
            RepositoryReadinessMode::LocalOnly,
            Some("a".repeat(40)),
            Some("b".repeat(64)),
            vec![
                dimension(
                    ReadinessDimensionId::UpgradeCompatibility,
                    ReadinessState::Unknown,
                ),
                dimension(
                    ReadinessDimensionId::RepositoryDeployment,
                    ReadinessState::NotReady,
                ),
                dimension(
                    ReadinessDimensionId::GraphAvailability,
                    ReadinessState::NotApplicable,
                ),
            ],
        );
        assert_eq!(report.schema_version, 2);
        assert_eq!(report.blockers.len(), 1);
        assert_eq!(report.warnings.len(), 1);
        assert_eq!(
            report
                .dimensions
                .iter()
                .map(|dimension| dimension.id)
                .collect::<Vec<_>>(),
            vec![
                ReadinessDimensionId::RepositoryDeployment,
                ReadinessDimensionId::GraphAvailability,
                ReadinessDimensionId::UpgradeCompatibility,
            ]
        );
        let json = serde_json::to_string(&report).unwrap();
        assert!(json.starts_with(
            "{\"schema_version\":2,\"repository_mode\":\"local_only\",\"operating_mode\":\"invalid\""
        ));
    }

    #[test]
    fn inspection_reports_missing_state_without_creating_it() {
        let repo = repository();
        let broker_db = repo.path().join(BROKER_DB_RELPATH);
        let onboarding = repo
            .path()
            .join(aethyme_enhance::onboarding::ONBOARDING_JSON_PATH);

        let report = inspect_repository_readiness(repo.path());

        assert_eq!(report.repository_mode, RepositoryReadinessMode::Absent);
        assert_eq!(report.operating_mode, RepositoryOperatingMode::Undeployed);
        assert_eq!(
            dimension_by_id(&report, ReadinessDimensionId::Coordination).state,
            ReadinessState::Limited
        );
        assert_eq!(
            dimension_by_id(&report, ReadinessDimensionId::GraphAvailability).state,
            ReadinessState::NotApplicable
        );
        assert!(!broker_db.exists());
        assert!(!onboarding.exists());
    }

    #[test]
    fn enabled_graph_without_verified_artifacts_is_limited() {
        let repo = repository();
        std::fs::create_dir_all(repo.path().join(".aethyme")).unwrap();
        std::fs::write(
            repo.path().join(CANONICAL_REPOSITORY_MARKER_PATH),
            "{\"schema_version\":1}\n",
        )
        .unwrap();
        std::fs::write(
            repo.path().join(".aethyme/config.toml"),
            "schema = 1\n[graph]\nauthority = \"committed_fragments\"\nrepository = \"example/repo\"\n",
        )
        .unwrap();

        let report = inspect_repository_readiness(repo.path());

        assert_eq!(
            dimension_by_id(&report, ReadinessDimensionId::GraphAvailability).state,
            ReadinessState::Limited
        );
        assert!(!repo.path().join(".aethyme/graph").exists());
        assert!(!repo.path().join(".aethyme/graph_store.redb").exists());
    }

    #[test]
    fn older_and_newer_repository_schemas_are_not_ready() {
        let repo = repository();
        std::fs::create_dir_all(repo.path().join(".aethyme")).unwrap();
        std::fs::write(repo.path().join(".aethyme/config.toml"), "schema = 1\n").unwrap();
        let marker = repo.path().join(CANONICAL_REPOSITORY_MARKER_PATH);
        for schema in [0, REPOSITORY_SCHEMA_VERSION + 1] {
            std::fs::write(&marker, format!("{{\"schema_version\":{schema}}}\n")).unwrap();
            let report = inspect_repository_readiness(repo.path());
            assert_eq!(
                dimension_by_id(&report, ReadinessDimensionId::UpgradeCompatibility).state,
                ReadinessState::NotReady
            );
            assert_eq!(report.operating_mode, RepositoryOperatingMode::Invalid);
        }
    }
}
