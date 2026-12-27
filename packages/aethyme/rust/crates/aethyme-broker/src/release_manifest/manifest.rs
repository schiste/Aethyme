//! Building a release manifest and finding an artifact in it.

use super::*;

impl ReleaseManifest {
    pub fn new(
        version: impl Into<String>,
        source_sha: impl Into<String>,
        release_channel: impl Into<String>,
        artifacts: Vec<ReleaseArtifact>,
        installer: ReleaseInstaller,
    ) -> Self {
        Self {
            artifacts,
            compatibility: ReleaseCompatibility {
                broker_storage: ReleaseBrokerStorageCompatibility {
                    current_schema: BROKER_STORAGE_CURRENT_SCHEMA,
                    minimum_readable_schema: BROKER_STORAGE_MINIMUM_SCHEMA,
                },
                engine_protocol: ENGINE_PROTOCOL_VERSION,
                minimum_git_version: MINIMUM_GIT_VERSION.to_string(),
                repository_schema: REPOSITORY_SCHEMA_VERSION,
                graph_refresh_plan_schema: GRAPH_REFRESH_PLAN_SCHEMA_VERSION,
            },
            installer,
            release_channel: release_channel.into(),
            required_binaries: required_binaries(),
            schema_version: RELEASE_MANIFEST_SCHEMA_VERSION,
            source_sha: source_sha.into(),
            supported_platforms: RELEASE_TARGETS
                .iter()
                .map(|target| (*target).to_string())
                .collect(),
            version: version.into(),
        }
    }

    pub fn artifact_for_target(&self, target: &str) -> Option<&ReleaseArtifact> {
        self.artifacts
            .iter()
            .find(|artifact| artifact.target == target)
    }
}
