"""The hard limits: tokens across every attempt, and seconds the runner has been active."""

from __future__ import annotations

from .collect import usage_of

SPENT_WITHOUT_EVIDENCE = (
    "done",
    "completed",
    "failed_task",
    "timed_out",
    "rate_limited",
    "blocked_approval",
)


def tokens_used(state: dict) -> tuple[int, bool]:
    """`(known tokens, whether an agent that reached the model left its usage unknown)`."""
    known, unknown = 0, False
    for trial in state["trials"]:
        for attempt in trial["attempts"]:
            for agent in attempt["agents"]:
                usage = agent.get("usage") or agent.get("live") or {}
                total = usage.get("total")
                known += total or 0
                finished = "usage" in agent and agent["outcome"] in SPENT_WITHOUT_EVIDENCE
                unknown = unknown or (finished and total is None)
    return known, unknown


def live_usage(agent: dict) -> None:
    logs = agent.get("log_files") or []
    if logs and agent.get("live_bytes") != agent.get("log_bytes"):
        agent.update(live={"total": usage_of(logs)["total"]}, live_bytes=agent["log_bytes"])


def exceeded(run) -> str | None:
    limits = run.suite.limits
    known, unknown = tokens_used(run.state)
    if run.state["active_seconds"] >= limits.max_wall_seconds:
        return "wall_limit"
    if known > limits.max_tokens:
        return "token_limit"
    if unknown:
        return "token_usage_unknown"
    return None
