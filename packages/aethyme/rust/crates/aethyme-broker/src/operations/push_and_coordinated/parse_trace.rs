//! Parsing a Git transfer trace.

use super::*;

pub(super) fn parse_git_transfer_trace(contents: &str) -> GitTransferTrace {
    // Child ids are numbered per process, so a nested Git command's child 1
    // is not the top-level push's child 1: key them by session id too.
    let mut pre_push_children = BTreeSet::new();
    let mut trace = GitTransferTrace::default();
    // The top-level process's start, as (wall clock of day, `t_abs`) in us.
    // Trace2 puts no process-relative clock on `child_start` or
    // `region_leave`, only the wall-clock `time`, so offsets are measured
    // from the `start` event, which carries both.
    let mut process_start: Option<(i64, u64)> = None;
    let since_start_ms = |event: &serde_json::Value, start: Option<(i64, u64)>| {
        let (start_time, start_abs) = start?;
        let at = trace2_time_of_day_us(event.get("time"))?;
        let elapsed = u64::try_from((at - start_time).rem_euclid(MICROS_PER_DAY)).ok()?;
        Some((elapsed.saturating_add(start_abs) + 500) / 1000)
    };
    for line in contents.lines() {
        let Ok(event) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        // A hook's own Git commands inherit GIT_TRACE2_EVENT and append to the
        // same file with a nested `parent/child` session id; their clocks
        // start at their own launch, so only top-level events are timed.
        let sid = event.get("sid").and_then(serde_json::Value::as_str);
        let top_level = sid.is_none_or(|sid| !sid.contains('/'));
        let kind = event.get("event").and_then(serde_json::Value::as_str);
        if top_level {
            let transport_push_region = |label: &str| {
                event.get("category").and_then(serde_json::Value::as_str) == Some("transport_push")
                    && event.get("label").and_then(serde_json::Value::as_str) == Some(label)
            };
            match kind {
                Some("region_enter") if transport_push_region("get_refs_list") => {
                    trace.remote_refs_list_started = true;
                }
                Some("region_leave") if transport_push_region("get_refs_list") => {
                    trace.remote_refs_list_finished = true;
                }
                Some("region_enter") if transport_push_region("push_refs") => {
                    trace.push_refs_started = true;
                }
                Some("exit" | "atexit") if trace.exit_code.is_none() => {
                    trace.exit_code = event.get("code").and_then(serde_json::Value::as_i64);
                }
                _ => {}
            }
        }
        match kind {
            Some("start") if top_level && process_start.is_none() => {
                process_start =
                    trace2_time_of_day_us(event.get("time")).zip(trace2_us(event.get("t_abs")));
            }
            Some("region_leave")
                if top_level
                    && trace.remote_refs_read_ms.is_none()
                    && event.get("label").and_then(serde_json::Value::as_str)
                        == Some("get_refs_list") =>
            {
                trace.remote_refs_read_ms = since_start_ms(&event, process_start);
            }
            Some("child_start") => {
                let Some(arguments) = event
                    .get("argv")
                    .or_else(|| event.get("child").and_then(|child| child.get("argv")))
                else {
                    continue;
                };
                let Some(arguments) = arguments.as_array() else {
                    continue;
                };
                let command = arguments
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_ascii_lowercase();
                let is_hook_child = (event.get("child_class").and_then(serde_json::Value::as_str)
                    == Some("hook")
                    && event.get("hook_name").and_then(serde_json::Value::as_str)
                        == Some("pre-push"))
                    || arguments
                        .first()
                        .and_then(serde_json::Value::as_str)
                        .and_then(|program| Path::new(program).file_name())
                        .is_some_and(|name| name == "pre-push");
                if top_level && is_hook_child {
                    trace.top_level_pre_push_hook_child = true;
                }
                if command.contains("pre-push") {
                    trace.pre_push_hook = true;
                    if let Some(child_id) =
                        event.get("child_id").and_then(serde_json::Value::as_u64)
                    {
                        pre_push_children.insert((sid.map(str::to_owned), child_id));
                    }
                    if top_level && trace.pre_push_hook_started_ms.is_none() {
                        trace.pre_push_hook_started_ms = since_start_ms(&event, process_start);
                    }
                }
                trace.remote_transport |= ["receive-pack", "upload-pack", "git-remote-", "ssh"]
                    .iter()
                    .any(|marker| command.contains(marker));
            }
            Some("child_exit")
                if event
                    .get("child_id")
                    .and_then(serde_json::Value::as_u64)
                    .is_some_and(|child_id| {
                        pre_push_children.contains(&(sid.map(str::to_owned), child_id))
                    }) =>
            {
                if event
                    .get("code")
                    .and_then(serde_json::Value::as_i64)
                    .is_some_and(|code| code != 0)
                {
                    trace.pre_push_hook_failed = true;
                }
                if top_level && trace.pre_push_hook_ms.is_none() {
                    trace.pre_push_hook_ms =
                        trace2_us(event.get("t_rel")).map(|micros| (micros + 500) / 1000);
                }
            }
            _ => {}
        }
    }
    trace
}
