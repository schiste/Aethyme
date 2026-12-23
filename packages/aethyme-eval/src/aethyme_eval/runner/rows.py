"""One flat row per trial, from its last attempt. Unknown stays `None`."""

from __future__ import annotations

from ..shared.usage import add_known

METRICS = ("turns", "input", "cached", "output", "tool_calls", "wall_seconds")
# Numbers a task's own scorer reports, carried into the report when present.
MEASURES = (
    "tasks_passing_hidden",
    "overlaps_resolved",
    "conflicts_caught_before_merge",
    "broken_merges_reaching_main",
)
NEVER_RAN = ("infrastructure_error", "launch_failed", "blocked_trust")


def row(trial: dict) -> dict:
    attempt = trial["attempts"][-1] if trial["attempts"] else {}
    agents = attempt.get("agents", [])
    result = {key: trial[key] for key in ("id", "arm", "task", "provider", "repetition", "outcome")}
    for key in METRICS[:-1]:
        result[key] = add_known((a.get("usage") or {}).get(key) for a in agents)
    head = attempt.get("headline") or {}
    result.update({key: head[key] for key in MEASURES if key in head})
    started, ended = attempt.get("started"), attempt.get("ended")
    result.update(
        wall_seconds=round(ended - started, 1) if started and ended else None,
        attempts=len(trial["attempts"]),
        hook_ran=attempt.get("hook_ran"),
        check_passed=attempt.get("check_passed"),
        success=None
        if trial["outcome"] is None or trial["outcome"] in NEVER_RAN
        else trial["outcome"] == "completed",
        detail=sorted({a["detail"] for a in agents if a.get("detail")}) or [attempt.get("detail")],
    )
    return result


def measured(table: list) -> list:
    """The common metrics, plus the scorer's own where a task reports them."""
    return [*METRICS, *[k for k in MEASURES if any(k in r for r in table)]]
