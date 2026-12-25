//! Attaching structured fields to the command.

use super::*;

/// Attach one structured field, `name`, to the command's metric line. For
/// facts that are not durations, such as a lock's queue position or who held
/// it. An object merges into an object already attached under that name (its
/// keys win); anything else replaces it. Free when no command is recording.
pub(crate) fn attach(name: &'static str, value: serde_json::Value) {
    ACTIVE.with(|active| {
        if let Some(recorder) = active.borrow().as_ref()
            && let Ok(mut accumulated) = recorder.0.lock()
        {
            if let serde_json::Value::Object(fields) = &value
                && let Some(serde_json::Value::Object(existing)) =
                    accumulated.attachments.get_mut(name)
            {
                existing.extend(fields.clone());
            } else {
                accumulated.attachments.insert(name, value);
            }
        }
    });
}

/// Append `entry` to the array attached under `name`, keeping at most `max`
/// entries (later ones are dropped): a bounded sample of a recurring event
/// for one recorded run. Free when no command is recording.
pub(crate) fn attach_bounded_sample(name: &'static str, entry: serde_json::Value, max: usize) {
    ACTIVE.with(|active| {
        if let Some(recorder) = active.borrow().as_ref()
            && let Ok(mut accumulated) = recorder.0.lock()
        {
            match accumulated.attachments.get_mut(name) {
                Some(serde_json::Value::Array(entries)) => {
                    if entries.len() < max {
                        entries.push(entry);
                    }
                }
                _ => {
                    if max > 0 {
                        accumulated
                            .attachments
                            .insert(name, serde_json::Value::Array(vec![entry]));
                    }
                }
            }
        }
    });
}

/// Count `id` under `name` once, however often it is seen while recording.
/// The metric line carries only how many distinct ids were seen
/// (`phase_distinct_counts`), never the ids.
pub(crate) fn add_distinct(name: &'static str, id: i64) {
    ACTIVE.with(|active| {
        if let Some(recorder) = active.borrow().as_ref()
            && let Ok(mut accumulated) = recorder.0.lock()
        {
            accumulated.distinct.entry(name).or_default().insert(id);
        }
    });
}
