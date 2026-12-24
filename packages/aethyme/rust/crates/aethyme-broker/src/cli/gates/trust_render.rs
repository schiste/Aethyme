//! Printing what `broker advanced trust` shows.

use super::*;

pub(super) fn render_trust_sources(sources: &[crate::broker::gate_trust::PolicySource]) {
    if sources.is_empty() {
        out!("This repository defines no gate or prepare commands.");
    }
    for source in sources {
        out!(
            "{} policy {} ({}):",
            source.source,
            source.policy.policy_sha256,
            if source.trusted {
                "trusted"
            } else {
                "not trusted"
            }
        );
        for command in &source.policy.commands {
            out!(
                "  [{}] {}: {}",
                command.source,
                command.name,
                command.command
            );
        }
    }
}

/// Said before the prompt when environment commands are among them.
pub(super) fn render_environment_note(pending: &[crate::broker::gate_trust::PolicySource]) {
    if pending.iter().any(|source| !source.units.is_empty()) {
        eprintln!(
            "Environment commands also run when an environment is started, woken or \
             redeployed. Approval covers their text, not the scripts they call."
        );
    }
}
