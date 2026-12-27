//! Advice on unverified and unstable runtime probes.

use super::*;

impl Broker {
    /// Warn when the last preparation could not verify a runtime probe: that
    /// checkout reinstalls on every preparation, never reports current, and a
    /// `required_for_hooks` step then blocks its hooks. One metadata read.
    pub(super) fn push_unverified_runtime_probe_advice(&self, view: &mut StatusView) {
        let Some(record) = self.unverified_runtime_probes() else {
            return;
        };
        view.advice.push(StatusAdvice {
            id: "prepare.runtime-probe-unverified",
            severity: StatusAdviceSeverity::Warning,
            reason: "a runtime probe that cannot start, fails or times out keys each preparation uniquely, so the checkout reinstalls every time, never reports current, and hooks requiring preparation refuse",
            summary: format!(
                "session {} could not verify runtime probe(s): {}; fix the probe command in .aethyme/prepare.toml or install the runtime",
                record.session_id,
                record
                    .runtimes
                    .iter()
                    .map(|probe| format!("{} ({})", probe.name, probe.reason))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            session_id: Some(record.session_id),
            queue_entry_id: None,
            evidence: vec![format!("observed at (ms since epoch): {}", record.at_ms)],
            commands: vec![format!(
                "aethyme broker submit prepare status --session {} --json",
                record.session_id
            )],
        });
    }

    /// Warn when a runtime probe printed different output for the same
    /// executable on consecutive preparations: each preparation then rekeys.
    /// One metadata read.
    pub(super) fn push_unstable_runtime_probe_advice(&self, view: &mut StatusView) {
        let Some(record) = self.unstable_runtime_probes() else {
            return;
        };
        view.advice.push(StatusAdvice {
            id: "prepare.runtime-probe-unstable",
            severity: StatusAdviceSeverity::Warning,
            reason: "the prepared state is keyed on each runtime probe's output; a probe whose output changes while its executable does not makes every preparation reinstall",
            summary: format!(
                "runtime probe output changed for an unchanged executable: {}; make the probe print only the runtime's version",
                record.runtimes.join(", ")
            ),
            session_id: None,
            queue_entry_id: None,
            evidence: vec![format!("observed at (ms since epoch): {}", record.at_ms)],
            commands: vec!["aethyme broker status --json".into()],
        });
    }
}
