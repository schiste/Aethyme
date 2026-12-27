//! Which task a record's time falls in.

use super::*;

pub(super) type TaskKey = (i64, i64);

pub(super) struct TaskWindows(pub(super) BTreeMap<i64, Vec<i64>>);

impl TaskWindows {
    pub(super) fn new(
        input: &crate::insights::InsightsInput,
        events: &[crate::types::Event],
    ) -> Self {
        let mut starts: BTreeMap<_, _> = input
            .sessions
            .iter()
            .map(|session| (session.session_id, vec![session.created_at]))
            .collect();
        for event in events
            .iter()
            .filter(|event| event.kind == crate::events::SESSION_REUSED)
        {
            if let Some(list) = event.session_id.and_then(|id| starts.get_mut(&id)) {
                list.push(event.ts);
            }
        }
        for list in starts.values_mut() {
            list.sort_unstable();
            list.dedup();
        }
        Self(starts)
    }

    pub(super) fn at(&self, id: i64, timestamp: i64) -> Option<TaskKey> {
        let starts = self.0.get(&id)?;
        let index = starts
            .partition_point(|start| *start <= timestamp)
            .checked_sub(1)?;
        Some((id, starts[index]))
    }
}
