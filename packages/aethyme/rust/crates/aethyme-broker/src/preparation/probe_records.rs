//! Unstable and unverified runtime probes.

use super::*;

impl Broker {
    /// Remember runtimes whose probe printed a different output for the same
    /// executable on two consecutive preparations, for `broker status`.
    pub(super) fn record_unstable_runtime_probes(&mut self, runtimes: &[String]) {
        if runtimes.is_empty() {
            return;
        }
        let record = UnstableRuntimeProbes {
            runtimes: runtimes.to_vec(),
            at_ms: now_ms(),
        };
        let written = serde_json::to_string(&record)
            .map_err(|error| error.to_string())
            .and_then(|value| {
                self.store()
                    .meta_set(UNSTABLE_RUNTIME_PROBES_KEY, &value)
                    .map_err(|error| error.to_string())
            });
        crate::warn_unrecorded("record unstable runtime probes", written);
    }

    /// Remember this repository's last unverified runtime probes (or that
    /// there are none), for `broker status`: such a checkout never reports
    /// current, so a `required_for_hooks` step blocks its hooks.
    pub(super) fn record_unverified_runtime_probes(
        &mut self,
        session_id: i64,
        probes: &[package_store::RuntimeIdentity],
    ) {
        let failing = probes
            .iter()
            .filter(|probe| {
                probe.runtime_identity == Some(package_store::RuntimeIdentityState::Unverified)
            })
            .map(|probe| UnverifiedRuntimeProbe {
                name: probe.name.clone(),
                reason: probe
                    .unverified_reason
                    .clone()
                    .unwrap_or_else(|| "the probe failed".into()),
            })
            .collect::<Vec<_>>();
        if failing.is_empty() && self.unverified_runtime_probes().is_none() {
            return;
        }
        let record = UnverifiedRuntimeProbes {
            session_id,
            runtimes: failing,
            at_ms: now_ms(),
        };
        let written = serde_json::to_string(&record)
            .map_err(|error| error.to_string())
            .and_then(|value| {
                self.store()
                    .meta_set(UNVERIFIED_RUNTIME_PROBES_KEY, &value)
                    .map_err(|error| error.to_string())
            });
        crate::warn_unrecorded("record unverified runtime probes", written);
    }
}
