"""Three-arm replay for predeclared Playground tasks. No provider access."""

import hashlib
import json
import random
from collections import defaultdict
from pathlib import Path

ARMS = ("clean", "installed", "candidate")
PATHS = ("task_only", "no_answer", "failed_tool")
METRICS = (
    "wall_ms",
    "agent_ms",
    "broker_ms",
    "dependency_ms",
    "rework",
    "human_corrections",
    "coordination_turns",
    "provider_tokens",
    "estimated_tokens",
    "provider_micro_usd",
    "estimated_micro_usd",
)


def identity(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, allow_nan=False).encode()).hexdigest()


def plan(tasks, clients, binaries, model, timeout, seed):
    if (
        len(set(clients)) < 2
        or not all(clients)
        or not tasks
        or not model
        or not 1 <= timeout <= 3600
        or len(tasks) * len(clients) > 100
    ):
        raise ValueError("require two clients and 1..100 bounded task/client pairs")
    if (
        set(binaries) != set(ARMS)
        or binaries["clean"] is not None
        or not all(isinstance(binaries[k], str) and len(binaries[k]) == 64 for k in ARMS[1:])
    ):
        raise ValueError("missing installed or candidate digest")
    rng = random.Random(seed)
    trials = []
    for task, prompt in sorted(tasks.items()):
        for client in sorted(set(clients)):
            for scenario in PATHS:
                cohort = {
                    "task": task,
                    "prompt_sha256": identity(prompt),
                    "client": client,
                    "path": scenario,
                    "model": model,
                    "effort": "low",
                    "snapshot": "16f3ed141728e35911e3a22fee64043b7a52d1fe",
                    "timeout_s": timeout,
                    "seed": seed,
                }
                for arm in rng.sample(ARMS, len(ARMS)):
                    spec = {"cohort": cohort, "arm": arm, "binary_sha256": binaries[arm]}
                    trials.append({"id": identity(spec), **spec})
    return {"schema": "knowledge-paired/v1", "trials": trials, "receipts": []}


def replay(path: Path):
    if not path.is_file() or path.stat().st_size > 4_000_000:
        raise ValueError("missing or oversized manifest")
    manifest = json.loads(path.read_text())
    result = compare(manifest)
    return {"manifest_sha256": identity(manifest), **result}


def compare(manifest):
    from .knowledge_stats import summarize

    if manifest["schema"] != "knowledge-paired/v1" or not 1 <= len(manifest["trials"]) <= 900:
        raise ValueError("unsupported schema or sample count")
    expected = {}
    groups = defaultdict(set)
    binaries = defaultdict(set)
    clients = set()
    for trial in manifest["trials"]:
        spec = {k: trial[k] for k in ("arm", "binary_sha256", "cohort")}
        cohort = trial["cohort"]
        arm = trial["arm"]
        if (
            trial["id"] != identity(spec)
            or trial["id"] in expected
            or arm not in ARMS
            or cohort["snapshot"] != "16f3ed141728e35911e3a22fee64043b7a52d1fe"
            or cohort["path"] not in PATHS
            or not cohort["model"]
            or not cohort["client"]
            or not cohort["task"]
            or not cohort["prompt_sha256"]
            or not cohort["effort"]
            or type(cohort["seed"]) is not int
            or (
                arm != "clean"
                and (
                    not isinstance(trial["binary_sha256"], str) or len(trial["binary_sha256"]) != 64
                )
            )
            or not 1 <= cohort["timeout_s"] <= 3600
        ):
            raise ValueError("invalid or duplicate trial")
        clients.add(cohort["client"])
        binaries[arm].add(trial["binary_sha256"])
        groups[identity({k: v for k, v in cohort.items() if k != "path"})].add(
            (arm, cohort["path"])
        )
        expected[trial["id"]] = trial
    if (
        len(clients) < 2
        or any(len(group) != 9 for group in groups.values())
        or binaries["clean"] != {None}
        or any(len(binaries[k]) != 1 or not all(binaries[k]) for k in ARMS[1:])
    ):
        raise ValueError("unequal cohorts or binary drift")
    rows = {r["id"]: r for r in manifest["receipts"]}
    if len(rows) != len(manifest["receipts"]) or rows.keys() - expected.keys():
        raise ValueError("unexpected or duplicate receipt")
    if rows.keys() != expected.keys():
        return {
            "decision": "inconclusive",
            "missing": len(expected) - len(rows),
            "planned": len(expected),
        }
    by_arm = defaultdict(dict)
    incomplete = False
    for key, trial in expected.items():
        row = rows[key]
        if row.get("observed_path") != trial["cohort"]["path"]:
            raise ValueError("unobserved scenario")
        if row["spec_sha256"] != key:
            raise ValueError("receipt settings differ from plan")
        for field in (*METRICS, "defects"):
            value = row.get(field)
            if value is not None and (type(value) is not int or not 0 <= value <= 10**15):
                raise ValueError("invalid numeric observation")
        checks = [row.get(k) for k in ("hidden", "suite", "blind_pass", "completed")]
        if any(value is not None and type(value) is not bool for value in checks):
            raise ValueError("invalid verdict")
        incomplete |= (
            None in checks
            or row.get("defects") is None
            or not row.get("wall_ms")
            or row.get("provider_micro_usd") is None
            or row.get("provider_tokens") is None
            or not row.get("agent_ms")
            or row.get("wall_ms", 0) > trial["cohort"]["timeout_s"] * 1000
            or any(
                row.get(k) is None for k in ("rework", "coordination_turns", "human_corrections")
            )
            or bool(row.get("harness_error", False))
        )
        success = all(checks) and row.get("defects") == 0
        by_arm[trial["arm"]][identity(trial["cohort"])] = dict(row, success=success)
    regression = False
    for key, row in by_arm["candidate"].items():
        for arm in ARMS[:2]:
            base = by_arm[arm][key]
            regression |= (
                base["success"]
                and not row["success"]
                and None
                not in [
                    row.get(k) for k in ("hidden", "suite", "blind_pass", "completed", "defects")
                ]
                or (
                    row.get("defects") is not None
                    and base.get("defects") is not None
                    and row["defects"] > base["defects"]
                )
            )
    summaries = {arm: summarize(list(by_arm[arm].values())) for arm in ARMS}
    incomplete |= not summaries["candidate"]["successes"]
    return {
        "decision": "reject" if regression else "inconclusive" if incomplete else "accept",
        "quality_regression": regression,
        "arms": summaries,
    }
