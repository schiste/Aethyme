"""Aggregate submission outcomes following delivered knowledge in one repository."""

import argparse
import json
import sys
from collections import Counter


def events(stream):
    # Retain only minimal join keys and outcomes. Input may span rotated logs.
    for line in stream:
        try:
            row = json.loads(line)
        except (ValueError, RecursionError):
            continue
        if not isinstance(row, dict):
            continue
        sid, stamp = row.get("session_id"), row.get("ts")
        if type(sid) is not int or type(stamp) is not int or sid <= 0:
            continue
        command, data = row.get("command"), row.get("knowledge_delivery")
        if command in ("hook.SessionStart", "hook.UserPromptSubmit"):
            if (row.get("hook_delivery") == "context" and isinstance(data, dict)
                    and data.get("status") == "verify_revision"
                    and data.get("mode") in ("append", "replace")
                    and type(data.get("included")) is int and data["included"] > 0):
                yield stamp, sid, "delivered"
        elif command in ("submit", "broker.submit"):
            code, outcome = row.get("exit"), row.get("outcome")
            if type(code) is int and code == 0 and outcome == "succeeded":
                yield stamp, sid, "success"
            elif (type(code) is int and code != 0) or outcome in ("failed", "refused"):
                yield stamp, sid, "error"
            else:
                yield stamp, sid, "unknown"


def summarize(stream):
    counts, pending = Counter(), {}
    for stamp, sid, event in sorted(events(stream), key=lambda row: row[0]):
        if event == "delivered":
            counts[event] += 1
            pending[sid] = stamp
        elif sid in pending and pending[sid] < stamp:
            del pending[sid]
            counts[event] += 1
    joined = counts["success"] + counts["error"] + counts["unknown"]
    return {
        "schema": "aethyme-knowledge-outcomes/v1",
        "delivered_windows": counts["delivered"],
        "joined_windows": joined,
        "unjoined_windows": counts["delivered"] - joined,
        "successful_outcomes": counts["success"],
        "error_outcomes": counts["error"],
        "unknown_outcomes": counts["unknown"],
        "interpretation": "Chronology alone cannot establish quality or causality.",
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("metrics", nargs="?", type=argparse.FileType("r"), default=sys.stdin)
    print(json.dumps(summarize(parser.parse_args().metrics), sort_keys=True))


if __name__ == "__main__":
    main()
