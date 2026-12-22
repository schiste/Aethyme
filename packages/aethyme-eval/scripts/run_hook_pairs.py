"""Run from a prepared, isolated trial worktree. Only use nonsensitive development prompts."""

import argparse
import json
import os
from pathlib import Path

from aethyme_eval.retrieval.hook_pairs import audit
from aethyme_eval.retrieval.host_audit import reconcile

if __package__:
    from .hook_profile import build, invoke
else:
    from hook_profile import build, invoke


def run(args, questions):
    folder = args.output
    inputs = [args.old, args.new, args.hook, args.prompts]
    if args.old_hook:
        inputs.append(args.old_hook)
    pins = [build(path) for path in inputs]
    folder.mkdir(mode=0o700, exist_ok=False)
    collected = []
    mismatches = 0
    with (
        (folder / "expected.jsonl").open("x") as host,
        (folder / "observed.jsonl").open("x") as observed,
        (folder / "samples.jsonl").open("x") as samples,
    ):
        # Seed the suppression state. Do not mix first-launch and warm observations.
        for j, arm in enumerate(("old", "new")):
            with open(os.devnull, "w") as discard:
                r, _ = invoke(args, arm, "changed", questions[j], discard, discard)
                (folder / ("first-" + arm + ".json")).write_text(json.dumps(r))
        for i in range(args.pairs):
            arm_order = ("old", "new") if i % 2 == 0 else ("new", "old")
            for arm, q in zip(arm_order, questions, strict=True):
                for phase in ("changed", "repeat"):
                    row, view = invoke(args, arm, phase, q, host, observed)
                    if phase == "changed":
                        mismatches += int(view is None)
                    elif view is not None:
                        mismatches += 1
                    # Compare the same query between arms in adjacent pairs.
                    if phase == "changed":
                        if i % 2 == 0:
                            if arm == "old":
                                previous = {}
                            previous[q] = view
                        else:
                            mismatches += int(previous[q] != view)
                    row["pair"] = 2 * (i // 2) + questions.index(q)
                    collected.append(row)
                    print(json.dumps(row), file=samples, flush=True)
    if pins != [build(path) for path in inputs]:
        raise ValueError("hook comparison input changed")
    result = audit(collected, args.pairs)
    with (
        (folder / "expected.jsonl").open("rb") as host,
        (folder / "observed.jsonl").open("rb") as observations,
    ):
        reconciliation = reconcile(host, observations, 20000)
    result.update(
        input_sha256=pins,
        mismatches=mismatches,
        host=reconciliation,
        branch_checks=sum(r["branch_checked"] for r in collected if r["arm"] == "new"),
    )
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("hook", "log", "old", "new", "prompts", "output"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--session", required=True)
    parser.add_argument("--pairs", type=int, default=40)
    parser.add_argument("--old-hook", type=Path, help="shim for the old arm")
    parser.add_argument("--old-warm", action="store_true", help="warm scope in the old arm")
    args = parser.parse_args()
    os.umask(0o077)
    prompts = json.loads(args.prompts.read_bytes())
    if (
        not 2 <= args.pairs <= 200
        or args.pairs % 2
        or not isinstance(prompts, list)
        or len(prompts) != 2
        or not all(isinstance(q, str) and q.strip() for q in prompts)
        or len(set(prompts)) != 2
    ):
        parser.error("two distinct prompts and an even count of 2 to 200 pairs required")
    report = run(args, prompts)
    print(json.dumps(report, allow_nan=False))
    return (
        3
        if report["excluded"]
        or report["mismatches"]
        or report["host"]["totals"]["unambiguous_coverage"] != 1
        else 0
    )


if __name__ == "__main__":
    raise SystemExit(main())
