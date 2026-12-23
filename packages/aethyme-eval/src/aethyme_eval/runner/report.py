"""Aggregates only: nothing from a transcript enters the report."""

from __future__ import annotations

from . import rows
from .fingerprint import differences
from .paired_stats import difference, spread


def arm_summary(mine: list, control: bool) -> dict:
    judged = [r for r in mine if r["success"] is not None]
    completed = [r for r in mine if r["outcome"] in ("completed", "failed_task")]
    hooked = sum(bool(r["hook_ran"]) for r in mine)
    return {
        "control": control,
        "trials": len(mine),
        "finished": sum(bool(r["outcome"]) for r in mine),
        "judged": len(judged),
        "successes": sum(r["success"] for r in judged),
        "aethyme_hook_ran": hooked,
        "metrics_over_ended_turns": {
            k: spread([r.get(k) for r in completed]) for k in rows.measured(completed)
        },
    }


def contrasts(table: list, baseline: str, arms: list, seed: int) -> dict:
    """Each arm against the baseline, paired on (task, provider, repetition)."""
    keyed = {(r["arm"], r["task"], r["provider"], r["repetition"]): r for r in table}
    result = {}
    for arm in (a for a in arms if a != baseline):
        pairs = [
            (keyed[(baseline, *key[1:])], r)
            for key, r in keyed.items()
            if key[0] == arm and (baseline, *key[1:]) in keyed
        ]
        ended = [
            (a, b) for a, b in pairs if {a["outcome"], b["outcome"]} <= {"completed", "failed_task"}
        ]
        result[f"{arm} - {baseline}"] = {
            "success": difference(
                [
                    (a["success"], b["success"])
                    for a, b in pairs
                    if None not in (a["success"], b["success"])
                ],
                seed,
            ),
            **{
                k: difference([(a.get(k), b.get(k)) for a, b in ended], seed)
                for k in rows.measured(table)
            },
        }
    return result


def statements(run, table: list) -> list[str]:
    """What a reader must know before believing a difference."""
    said = [
        "Every arm ran with this machine's own Claude and Codex logins, settings, plugins, hooks "
        "and MCP servers; differences are relative to that shared setup, not to a clean agent.",
        "Token totals include that setup's fixed context; compare paired differences, not totals.",
        "Work folders are reused: whatever a CLI keeps by folder path, such as memory or history, "
        "carries from one trial to the next.",
    ]
    if any((arm.start or run.suite.start) == "parent" for arm in run.suite.arms.values()):
        said.append(
            "Agents started in the folder above the repository: project instructions and "
            "hooks inside repo/ may not have loaded at start."
        )
    for arm in run.suite.arms.values():
        hooked = sum(bool(r["hook_ran"]) for r in table if r["arm"] == arm.name)
        if arm.control and hooked:
            said.append(
                f"Control arm {arm.name} is not 'without Aethyme': Aethyme's own hook ran "
                f"in {hooked} of its trials."
            )
    return said


def build(run) -> dict:
    table = [rows.row(trial) for trial in run.state["trials"]]
    arms = [a for a in run.suite.arms if any(r["arm"] == a for r in table)]
    baseline = next((a for a in arms if run.suite.arms[a].control), arms[0])
    records = {
        a: [
            t["attempts"][-1]["setup"]
            for t in run.state["trials"]
            if t["arm"] == a and t["attempts"] and t["attempts"][-1].get("setup")
        ]
        for a in arms
    }
    refused = differences({a: r for a, r in records.items() if r}, run.suite.arms)
    return {
        "suite": run.suite.name,
        "run_id": run.state["run_id"],
        "backend": run.state["backend"],
        "halted": run.state["halted"],
        "active_seconds": round(run.state["active_seconds"], 1),
        "arms": {
            a: arm_summary([r for r in table if r["arm"] == a], run.suite.arms[a].control)
            for a in arms
        },
        "comparison_refused": refused,
        "paired": {} if refused else contrasts(table, baseline, arms, run.suite.seed),
        "unsuccessful": [r for r in table if r["success"] is not True],
        "recorded_setup": {a: r[0] for a, r in records.items() if r},
        "limits_of_this_result": statements(run, table),
    }
