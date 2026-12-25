//! What the priority lane remembers about groups.

use super::*;

/// How selection left a priority group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PriorityOutcome {
    Selected,
    Kept,
    Deferred,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct PriorityMemo {
    #[serde(default)]
    pub(super) entries: std::collections::BTreeMap<String, PriorityMemoEntry>,
}

impl PriorityMemo {
    pub(super) fn decode(raw: Option<&str>) -> Self {
        raw.and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default()
    }

    /// Whether `path` was judged recently with the same merged state.
    pub(super) fn recently_judged(&self, path: &str, merged: bool, now_ms: i64) -> bool {
        self.entries
            .get(path)
            .is_some_and(|entry| entry.merged == merged && now_ms < entry.retry_at_ms)
    }

    /// Remember a judged priority group, whatever selection made of it: a
    /// selected one that apply then keeps, or a deferred one, must not be
    /// picked first on every pass and hold the lane.
    #[cfg(test)]
    pub(super) fn remember(
        &mut self,
        path: String,
        merged: bool,
        outcome: PriorityOutcome,
        now_ms: i64,
    ) {
        self.remember_with(path, merged, outcome, None, now_ms);
    }

    /// [`Self::remember`], with the stable keep a kept group got. A stable
    /// keep is not judged ahead of the lap again until its state changes
    /// (checked by the caller against the group, see
    /// [`StablePriorityKeep::still_holds`]) or its merged state does; the
    /// time limit is the keep memo's own re-proof age, far longer than a lap.
    pub(super) fn remember_with(
        &mut self,
        path: String,
        merged: bool,
        outcome: PriorityOutcome,
        stable: Option<StablePriorityKeep>,
        now_ms: i64,
    ) {
        let stable = stable.filter(|_| outcome == PriorityOutcome::Kept);
        let (wait, outcome) = match outcome {
            PriorityOutcome::Selected => (PRIORITY_REJUDGE_MS, "selected"),
            PriorityOutcome::Kept if stable.is_some() => (KEEP_MEMO_MAX_AGE_MS, "kept"),
            PriorityOutcome::Kept => (PRIORITY_REJUDGE_MS, "kept"),
            PriorityOutcome::Deferred => (PRIORITY_DEFER_MS, "deferred"),
        };
        self.entries.insert(
            path,
            PriorityMemoEntry {
                judged_at_ms: now_ms,
                merged,
                retry_at_ms: now_ms.saturating_add(wait),
                outcome: outcome.into(),
                apply_code: None,
                stable,
            },
        );
    }
}
