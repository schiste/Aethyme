"""Summarize local opt-in trial events without exporting any user or session keys."""

import argparse
import json
import re
from collections import Counter
from pathlib import Path

TRACE = re.compile(r"[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}")
HOOKS = ("hook.UserPromptSubmit", "hook.SessionStart")
READS = ("read", "review", "neighborhood", "impact", "explain", "artifact", "handoff")
SUBMIT = ("submit", "broker.submit")
STAGES = (
    "visible",
    "text_matches",
    "linked_candidates",
    "ranked",
    "relation_results",
    "rank_byte_drops",
    "rank_limit_drops",
)
SLOTS = ("distinct_paths", "repeated_path_slots", "abridged", "located", "excerpt_bytes")


def add_counts(sample, counts):
    for label, keys in (("ranking", STAGES), ("projection", SLOTS)):
        section = sample.get(label)
        if not isinstance(section, dict):
            continue
        if not all(type(section.get(key)) is int and section[key] >= 0 for key in keys):
            counts["invalid_sections"] += 1
            continue
        counts[label + "_samples"] += 1
        for key in keys:
            counts[key] += section[key]
        if section.get("traversal_truncated") is True:
            counts["traversal_truncated"] += 1


def summarize(lines):
    counts = Counter()
    windows = {}
    for line in lines:
        try:
            row = json.loads(line)
            if not isinstance(row, dict) or not isinstance(row.get("command"), str):
                raise ValueError
        except (ValueError, TypeError, RecursionError):
            counts["malformed"] += 1
            continue
        command = row["command"]
        hook = command in HOOKS
        submit = command in SUBMIT
        if not (hook or submit or command.startswith("knowledge.")):
            continue
        counts["events"] += 1
        sample = row.get("knowledge_delivery" if hook else "knowledge_request")
        if not isinstance(sample, dict):
            sample = {}
            if not submit:
                counts["missing_sample"] += 1
        add_counts(sample, counts)
        if sample.get("status") in ("stale", "partial", "denied", "cancelled", "unavailable"):
            counts[sample["status"]] += 1
        if sample.get("navigation_only") is True:
            counts["navigation_only"] += 1
        if hook and row.get("hook_delivery") == "silent" and sample.get("mode") == "unchanged":
            counts["suppressed"] += 1
        sent = (
            hook
            and row.get("hook_delivery") == "context"
            and sample.get("mode") in ("replace", "append")
            and sample.get("status") == "verify_revision"
            and type(sample.get("included")) is int
            and sample["included"] > 0
            and type(row.get("output_bytes")) is int
            and row["output_bytes"] > 0
        )
        opened = (
            not hook
            and not submit
            and sample.get("operation") in READS
            and sample.get("status") in ("ok", "partial")
            and row.get("exit") == 0
            and type(sample.get("citations")) is int
            and sample["citations"] > 0
        )
        counts["delivered"] += int(sent)
        counts["opened"] += int(opened)
        trace, ts = row.get("knowledge_trace"), row.get("ts")
        if (
            not isinstance(trace, str)
            or not TRACE.fullmatch(trace)
            or type(ts) is not int
            or ts <= 0
        ):
            counts["unlinked_events"] += 1
            continue
        counts["traced_events"] += 1
        if sent:
            if trace in windows:
                counts["superseded_windows"] += 1
            windows[trace] = (ts, False)
        elif trace in windows:
            start, read = windows[trace]
            if ts <= start:
                counts["ambiguous_order"] += 1
                continue
            if ts - start > 3600000:
                counts["expired_windows"] += 1
                del windows[trace]
            elif opened and not read:
                counts["windows_with_read"] += 1
                counts["time_to_read_sum_ms"] += ts - start
                windows[trace] = (start, True)
            elif submit:
                outcome = "unknown"
                if row.get("outcome") == "succeeded" and row.get("exit") == 0:
                    outcome = "succeeded"
                elif row.get("outcome") in ("failed", "refused", "environment_failure"):
                    outcome = "failed"
                counts["submit_" + outcome] += 1
                counts["submit_after_read"] += int(read)
                del windows[trace]
    counts["open_windows"] = len(windows)
    return {
        "schema": "aethyme-observed-evidence/v1",
        "counts": dict(counts),
        "mean_ms_to_observed_read": counts["time_to_read_sum_ms"] / counts["windows_with_read"]
        if counts["windows_with_read"]
        else None,
        "scope": "Launcher process tree, one hour maximum. A later read or submission does not prove attention, matching content, correctness or causation.",
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("metrics", type=Path)
    args = parser.parse_args()
    with args.metrics.open("rb") as source:
        print(json.dumps(summarize(source), sort_keys=True, allow_nan=False))


if __name__ == "__main__":
    main()
