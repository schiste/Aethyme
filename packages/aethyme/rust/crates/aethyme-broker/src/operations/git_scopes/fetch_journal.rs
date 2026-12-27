//! The journal of a narrow fetch.

use super::*;

impl FetchJournal {
    pub(in super::super) fn prepare(
        operation_id: i64,
        cwd: &Path,
        args: &[String],
        deadline: AdmissionDeadline,
        repository: &str,
    ) -> Result<Option<Self>, BrokerOpError> {
        use std::os::unix::fs::MetadataExt;
        let Some(footprint) = fetch_footprint(args) else {
            return Ok(None);
        };
        let common_directory = common_directory(cwd)?;
        let metadata =
            std::fs::metadata(&common_directory).map_err(|source| BrokerOpError::OperationIo {
                path: common_directory.clone(),
                source,
            })?;
        let pre_destination = observe_ref(cwd, &footprint.destination_ref, deadline, repository)?;
        let common_volume_uuid = crate::volume_identity::volume_identity(
            &common_directory,
            metadata.dev(),
            metadata.ino(),
        )
        .uuid();
        Ok(Some(Self {
            schema_version: 1,
            operation_id,
            repository: repository.into(),
            footprint,
            common_directory,
            common_volume_uuid,
            common_device: metadata.dev(),
            common_inode: metadata.ino(),
            pre_destination,
            provider: None,
            completion: None,
        }))
    }

    pub(in super::super) fn observe(&mut self, observation: ProviderObservation) {
        if self.provider.is_none() {
            self.provider = observation.identity;
        }
        if let Some((success, exit_code)) = observation.exit {
            self.completion = Some(FetchCompletion {
                pid: observation.pid,
                success,
                exit_code,
                observed_at: unix_now_ms(),
            });
        }
    }

    pub(in super::super) fn proves_provider_completion(&self) -> bool {
        matches!((&self.provider, &self.completion), (Some(provider), Some(completion))
            if provider.start_time.is_some() && provider.pid > 1
                && provider.pid as u32 == completion.pid
                && completion.observed_at > 0 && completion.exit_code.is_some()
                && (completion.success == (completion.exit_code == Some(0))))
    }

    /// Whether the journal names the live common Git directory: same path and
    /// inode, and the same volume (see [`fetch_common_directory_decision`]).
    /// A refusal is counted and reported; it leaves the unknown outcome to
    /// the repeatable-fetch resolution, exactly as before.
    pub(in super::super) fn matches_repository(&self, cwd: &Path) -> bool {
        use std::os::unix::fs::MetadataExt;
        let Ok(common) = common_directory(cwd) else {
            return false;
        };
        let Ok(metadata) = std::fs::metadata(&common) else {
            return false;
        };
        let live_volume =
            crate::volume_identity::volume_identity(&common, metadata.dev(), metadata.ino());
        match fetch_common_directory_decision(
            self,
            &common,
            metadata.dev(),
            metadata.ino(),
            live_volume.uuid(),
        ) {
            Ok(None) => true,
            Ok(Some(_rule)) => {
                crate::phase_telemetry::add(
                    "fetch_journal_common_volume_reproved",
                    std::time::Duration::ZERO,
                );
                true
            }
            Err(condition) if FETCH_COMMON_OBJECT_CONDITIONS.contains(&condition) => {
                // Another directory or object: the historical refusal, kept quiet.
                crate::phase_telemetry::add(
                    "fetch_journal_common_identity_refused",
                    std::time::Duration::ZERO,
                );
                false
            }
            Err(condition) => {
                crate::phase_telemetry::add(
                    "fetch_journal_common_volume_refused",
                    std::time::Duration::ZERO,
                );
                // Without a live UUID this is the historical exact device
                // refusal (every platform but macOS); report only what the
                // volume evidence itself decided.
                if live_volume.uuid().is_some() {
                    eprintln!(
                        "[coordination] fetch evidence of operation {} was not used \
                         ({FETCH_COMMON_VOLUME_REFUSED}: {condition})",
                        self.operation_id
                    );
                }
                false
            }
        }
    }
}
