//! The primary areas of a pack.

use super::*;

impl ContextPackInputs {
    pub(super) fn into_context_pack(self, task: TaskInput, budget: Budget) -> ContextPack {
        let anchor_confidence = if self.anchors.is_empty() {
            0.0
        } else if task.kind.is_explain_repo() && self.anchors.len() >= 3 {
            0.85
        } else {
            0.75
        };
        let scope_confidence = if self.in_scope.files.is_empty() && self.in_scope.areas.is_empty() {
            0.0
        } else if task.kind.is_explain_repo() && !self.in_scope.areas.is_empty() {
            0.8
        } else {
            0.70
        };

        let mut pack = ContextPack {
            task,
            summary: self.summary,
            signals: self.signals,
            overview: self.overview,
            anchors: self.anchors,
            in_scope: self.in_scope,
            out_of_scope: self.out_of_scope,
            dependencies: self.dependencies,
            impact: self.impact,
            snippets: self.snippets,
            file_contents: Vec::new(),
            risk_flags: self.risk_flags,
            navigation_order: self.navigation_order,
            budget,
            confidence: crate::context_pack::Confidence {
                anchor_confidence,
                scope_confidence,
            },
            activation_summary: self.activation_summary,
        };
        pack.sort();
        pack
    }
}
