"""Run a bounded offline five-arm development pilot using trusted adapters."""

import argparse
import json
import tempfile
import time
from pathlib import Path

from .evidence_cost import KEYS, TARIFF
from .evidence_trials import ARMS, compare, summarize
from .pilot_attempt import attempt
from .pilot_config import arm_order, check_config, digest


def run(config, frozen, snapshot, agent_script, verifier_script, scratch):
    """Return scorer-compatible runs, paired diagnostics and admission accounting."""
    snapshot, scratch = Path(snapshot).resolve(), Path(scratch).resolve()
    if scratch == snapshot or snapshot in scratch.parents:
        raise ValueError("scratch must be outside the snapshot")
    agent, verifier = (
        Path(agent_script).read_bytes(),
        Path(verifier_script).read_bytes(),
    )
    tasks = check_config(config, frozen, snapshot, agent, verifier)
    runs = {arm: {"sha256": digest(frozen), "results": {}} for arm in ARMS}
    planned_order = [[task["id"], arm] for i, task in enumerate(tasks) for arm in arm_order(i)]
    admitted = []
    stop = None
    known_tokens = estimated = actual_tool_nanousd = 0
    missing_usage = 0
    known_usage = dict.fromkeys(KEYS, 0)
    deadline = time.monotonic() + config["wall_seconds"]
    with tempfile.TemporaryDirectory(prefix="pilot-", dir=scratch) as root:
        root = Path(root)
        agent_path, verifier_path = root / "agent.py", root / "verifier.py"
        agent_path.write_bytes(agent)
        verifier_path.write_bytes(verifier)
        for index, task in enumerate(tasks):
            for arm in arm_order(index):
                max_cost = task["budget"] * max(task[TARIFF].values())
                if (
                    len(admitted) >= config["max_attempts"]
                    or known_tokens + task["budget"] > config["max_tokens"]
                    or estimated + max_cost > config["max_nanousd"]
                    or time.monotonic() >= deadline
                ):
                    stop = "admission_cap"
                    break
                admitted.append([task["id"], arm])
                row, stop = attempt(
                    task,
                    arm,
                    config,
                    snapshot,
                    agent_path,
                    verifier_path,
                    root,
                    deadline,
                )
                runs[arm]["results"][task["id"]] = row
                known_tokens += row.get("tokens", 0)
                for key in KEYS:
                    known_usage[key] += row.get("usage", {}).get(key, 0)
                estimated += row.get("estimated_token_nanousd", 0)
                actual_tool_nanousd += row.get("tool_nanousd", 0)
                missing_usage += int("usage" not in row)
                if task.get("critical") and arm in ("off", "links", "brief"):
                    outcomes = {
                        a: runs[a]["results"].get(task["id"], {}).get("verdict")
                        for a in ("off", "links", "brief")
                    }
                    if outcomes["brief"] == "failed" and "passed" in (
                        outcomes["off"],
                        outcomes["links"],
                    ):
                        stop = stop or "critical_regression"
                if stop:
                    break
            if stop:
                break
    slices = {
        "all": tasks,
        "historical": [task for task in tasks if task["historical"]],
        "negative": [task for task in tasks if task["negative"]],
    }
    return {
        "schema": "aethyme-offline-pilot/v1",
        "adapter_mode": config["adapter_mode"],
        "config_sha256": digest(json.dumps(config, sort_keys=True).encode()),
        "runs": runs,
        "comparison": compare(frozen, runs),
        "brief_vs_links": {
            name: summarize(rows, runs["links"]["results"], runs["brief"]["results"])
            for name, rows in slices.items()
        },
        "planned_order": planned_order,
        "admitted_order": admitted,
        "stop_reason": stop,
        "accounting": {
            "known_tokens": known_tokens,
            "known_usage": known_usage,
            "known_estimated_token_nanousd": estimated,
            "known_actual_tool_nanousd": actual_tool_nanousd,
            "attempts_with_unknown_usage": missing_usage,
            "total_usage_complete": missing_usage == 0,
            "not_admitted": len(planned_order) - len(admitted),
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in (
        "config",
        "tasks",
        "snapshot",
        "agent_script",
        "verifier_script",
        "scratch",
    ):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    try:
        report = run(
            json.loads(args.config.read_bytes()),
            args.tasks.read_bytes(),
            args.snapshot,
            args.agent_script,
            args.verifier_script,
            args.scratch,
        )
    except (OSError, ValueError, TypeError, RecursionError, OverflowError):
        parser.error("invalid pilot inputs or inaccessible scratch")
    print(json.dumps(report, sort_keys=True, allow_nan=False))


if __name__ == "__main__":
    main()
