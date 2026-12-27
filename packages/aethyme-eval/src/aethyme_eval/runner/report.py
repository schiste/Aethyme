"""Aggregates only: nothing from a transcript enters the report."""

from __future__ import annotations

from collections import Counter, defaultdict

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
    keyed = defaultdict(dict)
    for r in table:
        key = (r["task"], r["provider"], r["repetition"])
        keyed[r["arm"]][key] = r
    control = keyed[baseline]
    metrics = rows.measured(table)
    result = {}
    for arm in (a for a in arms if a != baseline):
        pairs = [(control[key], r) for key, r in keyed[arm].items() if key in control]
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
                for k in metrics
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
    hook_counts = Counter(r["arm"] for r in table if r["hook_ran"])
    for arm in run.suite.arms.values():
        hooked = hook_counts[arm.name]
        if arm.control and hooked:
            said.append(
                f"Control arm {arm.name} is not 'without Aethyme': Aethyme's own hook ran "
                f"in {hooked} of its trials."
            )
    return said


def build(run) -> dict:
    table = []
    by_arm = defaultdict(list)
    setups = defaultdict(list)
    for trial in run.state["trials"]:
        row = rows.row(trial)
        table.append(row)
        by_arm[row["arm"]].append(row)
        if trial["attempts"] and (setup := trial["attempts"][-1].get("setup")):
            setups[trial["arm"]].append(setup)
    arms = [a for a in run.suite.arms if a in by_arm]
    baseline = next((a for a in arms if run.suite.arms[a].control), arms[0])
    records = {a: setups[a] for a in arms if a in setups}
    refused = differences(records, run.suite.arms)
    return {
        "suite": run.suite.name,
        "run_id": run.state["run_id"],
        "backend": run.state["backend"],
        "halted": run.state["halted"],
        "active_seconds": round(run.state["active_seconds"], 1),
        "arms": {a: arm_summary(by_arm[a], run.suite.arms[a].control) for a in arms},
        "comparison_refused": refused,
        "paired": {} if refused else contrasts(table, baseline, arms, run.suite.seed),
        "unsuccessful": [r for r in table if r["success"] is not True],
        "recorded_setup": {a: r[0] for a, r in records.items()},
        "limits_of_this_result": statements(run, table),
    }
