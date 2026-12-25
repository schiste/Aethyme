//! Validating a release manifest.

use super::*;

impl ReleaseManifest {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != RELEASE_MANIFEST_SCHEMA_VERSION {
            return Err(format!(
                "unsupported release manifest schema {}",
                self.schema_version
            ));
        }
        if !valid_version(&self.version) {
            return Err("release manifest version is invalid".into());
        }
        if !matches!(self.source_sha.len(), 40 | 64) || !is_lower_hex(&self.source_sha) {
            return Err("release manifest source SHA must be a full lowercase object id".into());
        }
        if !matches!(self.release_channel.as_str(), "stable" | "preview") {
            return Err("release manifest channel must be stable or preview".into());
        }
        if self.required_binaries != required_binaries() {
            return Err("release manifest must require the complete Aethyme binary pair".into());
        }
        if self.compatibility.engine_protocol == 0 {
            return Err("release engine protocol must be positive".into());
        }
        if self.compatibility.broker_storage.minimum_readable_schema
            > self.compatibility.broker_storage.current_schema
        {
            return Err("release broker storage compatibility range is inverted".into());
        }
        validate_digest("installer", &self.installer.sha256)?;

        let supported = self
            .supported_platforms
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>();
        if supported.len() != self.supported_platforms.len() {
            return Err("release manifest contains duplicate supported platforms".into());
        }
        if self.artifacts.len() != supported.len() {
            return Err("release manifest must contain one artifact per supported platform".into());
        }
        let mut artifact_targets = BTreeSet::new();
        for artifact in &self.artifacts {
            if !supported.contains(&artifact.target) {
                return Err(format!(
                    "release artifact target {} is not supported",
                    artifact.target
                ));
            }
            if !artifact_targets.insert(artifact.target.clone()) {
                return Err(format!(
                    "release manifest contains duplicate artifact target {}",
                    artifact.target
                ));
            }
            if artifact.binaries != required_binaries() {
                return Err(format!(
                    "release artifact {} does not contain the complete Aethyme binary pair",
                    artifact.archive
                ));
            }
            let expected_archive = release_archive_filename(&self.version, &artifact.target);
            if artifact.archive != expected_archive {
                return Err(format!(
                    "release artifact {} does not match expected name {expected_archive}",
                    artifact.archive
                ));
            }
            validate_digest(&artifact.archive, &artifact.sha256)?;
        }
        if artifact_targets != supported {
            return Err("release manifest is missing a supported platform artifact".into());
        }
        Ok(())
    }
}
