//! Stored prebuild state and host activity.

use super::PrebuildState;
use crate::environments::lifecycle::Lifecycle;
use std::collections::BTreeMap;

pub(super) fn load_states(
    lifecycle: &Lifecycle,
    repository: &str,
) -> BTreeMap<String, PrebuildState> {
    lifecycle
        .store
        .prebuild_states()
        .unwrap_or_default()
        .into_iter()
        .filter(|(repo, ..)| repo == repository)
        .map(|(_, name, _, state)| (name, serde_json::from_str(&state).unwrap_or_default()))
        .collect()
}

/// The newest client activity of any environment on the host.
pub(super) fn host_last_activity(lifecycle: &Lifecycle) -> Option<i64> {
    lifecycle
        .store
        .list(None)
        .ok()?
        .iter()
        .filter_map(|record| record.last_activity_at)
        .max()
}

pub(super) fn short(text: &str) -> &str {
    &text[..12.min(text.len())]
}

pub(super) fn cut(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}
