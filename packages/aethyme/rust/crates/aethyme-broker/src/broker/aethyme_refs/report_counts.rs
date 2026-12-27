//! Counting what a pass examined, kept and removed.

use super::*;

impl AethymeRefsReport {
    pub(super) fn examine(&mut self, kind: Kind) {
        self.rule.examined += 1;
        *self
            .examined_by_kind
            .entry(kind.name().to_string())
            .or_default() += 1;
    }

    pub(super) fn keep(&mut self, kind: Kind, reason: &'static str) {
        *self
            .rule
            .kept_by_reason
            .entry(format!("{}_{reason}", kind.name()))
            .or_default() += 1;
        crate::phase_telemetry::add(kept_counter(kind.name(), reason), Duration::ZERO);
    }

    pub(super) fn removed(&mut self, kind: Kind, count: u64) {
        self.rule.removed += count;
        *self
            .removed_by_kind
            .entry(kind.name().to_string())
            .or_default() += count;
        for _ in 0..count {
            crate::phase_telemetry::add(kind.removed_counter(), Duration::ZERO);
        }
    }
}
