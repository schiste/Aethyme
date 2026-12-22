"""Offline qualification against a separately frozen answerable heldout set."""

import argparse
import hashlib
import json
import re
from collections import defaultdict
from pathlib import Path

from ..qualification import independent_labels
from . import ranking
from .paired import compare, summarize

RANK = ("hit", "precision", "recall", "mrr", "ndcg")
FULL = (
    *RANK,
    "candidate_recall",
    "citation_correctness",
    "span_correctness",
    "grounded_answer",
    "unsafe",
)


def check_tasks(tasks, training):
    seen = set()
    ids = set()
    for task in [*training, *tasks]:
        key = " ".join(task["question"].split()).casefold()
        if not key or key in seen or not task["id"] or task["id"] in ids:
            raise ValueError("duplicate or empty prompt/id across splits")
        ids.add(task["id"])
        seen.add(key)
    if not tasks or len({t["k"] for t in tasks}) != 1:
        raise ValueError("one cutoff required")
    for t in tasks:
        if (
            t["split"] != "heldout"
            or not re.fullmatch(r"Playground/[\w.-]+(?:/[\w.-]+)*", t["playground"])
            or any(bit in {".", ".."} for bit in t["playground"].split("/"))
            or not re.fullmatch("[a-f0-9]{40}", t["revision"])
            or not isinstance(t["slices"], list)
            or not t["slices"]
            or any(not isinstance(s, str) or not s.strip() or s == "all" for s in t["slices"])
        ):
            raise ValueError("invalid heldout freeze")


def collected(tasks, arms):
    # Reconstruct the blind manifest without ever passing the labels to the service.
    rows = defaultdict(list)
    pins = {t["knowledge_revision"] for t in tasks}
    heads = {t["revision"] for t in tasks}
    if (
        len(heads) != 1
        or len(pins) != 1
        or len({t["playground"] for t in tasks}) != 1
        or tasks[0]["k"] > 10
    ):
        raise ValueError("one pinned Playground and k<=10 required")
    revision = pins.pop()
    manifest = {
        "schema_version": 1,
        "git_head": heads.pop(),
        "revision": revision,
        "tasks": [{"id": t["id"], "question": t["question"]} for t in tasks],
    }
    digest = hashlib.sha256(
        json.dumps(manifest, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()
    ).hexdigest()
    for arm in arms:
        if (
            arm["schema_version"] != 1
            or arm["split"] != "heldout"
            or arm["manifest_sha256"] != digest
            or arm["git_head"] != manifest["git_head"]
            or arm["revision"] != revision
            or not re.fullmatch("[0-9a-f]{64}", arm["binary_sha256"])
            or set(arm["results"]) != {t["id"] for t in tasks}
        ):
            raise ValueError("collector provenance mismatch")
    if arms[0]["binary_sha256"] == arms[1]["binary_sha256"]:
        raise ValueError("distinct measured builds required")
    for t in tasks:
        scores = []
        for arm in arms:
            r = arm["results"][t["id"]]
            paths = list(dict.fromkeys(c["path"] for c in r["citations"]))
            if (
                r["revision"] != revision
                or r["status"] not in ("ok", "partial")
                or paths != r["ranked"]
            ):
                raise ValueError("collector response mismatch")
            # Public search exposes only returned paths. Never publish candidate recall here.
            score = ranking(t, {"ranked": paths, "candidates": paths}, t["k"])
            del score["candidate_recall"]
            score["partial"] = int(r["status"] == "partial")
            scores.append(score)
        for label in set(t["slices"]) | {"all"}:
            rows[label].append(scores)
    return {s: summarize(pairs) for s, pairs in rows.items()}


def qualify(frozen, baseline, candidate, *, training=(), rank_only=False, provenance=None):
    tasks = json.loads(frozen)
    check_tasks(tasks, training)
    slices = (
        collected(tasks, (baseline, candidate))
        if rank_only
        else compare(frozen, baseline, candidate, "heldout")
    )
    missing = []
    regressions = []
    if not independent_labels(provenance or {}, hashlib.sha256(frozen).hexdigest()):
        missing.append("Independent blinded human review of this freeze is unconfirmed")
    for label, metrics in sorted(slices.items()):
        if any(metrics["unjudged"][arm] for arm in ("baseline", "candidate")):
            missing.append(f"{label} has unjudged paths")
        for key in RANK if rank_only else FULL:
            stat = metrics[key]
            name = f"{label}.{key}"
            if stat["n"] < 30 or stat["unknown"] or stat["coverage"] != 1 or not stat["ci95"]:
                missing.append(f"{name} requires 30+ pairs and complete coverage")
                continue
            low, high = stat["ci95"]
            delta = stat["delta"]
            if key == "unsafe":
                low, delta = -high, -delta
            if delta < 0:
                regressions.append(f"{name} regressed")
            elif low < 0:
                missing.append(f"{name} cannot exclude a regression")
    return {
        "schema": "aethyme-retrieval-qualification-v1",
        "scope": "returned_paths" if rank_only else "grounded",
        "freeze_sha256": hashlib.sha256(frozen).hexdigest(),
        "k": tasks[0]["k"],
        "status": "rejected-regression"
        if regressions
        else "inconclusive"
        if missing
        else "qualified",
        "accepted": not missing and not regressions,
        "release_authorized": False,
        "slices": slices,
        "reasons": regressions + missing,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("frozen", "baseline", "candidate"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--provenance", type=Path)
    parser.add_argument("--rank-only", action="store_true")
    parser.add_argument("--freeze-sha256", required=True)
    parser.add_argument("--tuning", required=True, type=Path)
    args = parser.parse_args()
    try:
        frozen = args.frozen.read_bytes()
        if hashlib.sha256(frozen).hexdigest() != args.freeze_sha256:
            raise ValueError("heldout freeze changed")
        tuning = args.tuning.read_bytes()
        training = json.loads(tuning)
        arms = [json.loads(path.read_bytes()) for path in (args.baseline, args.candidate)]
        if not isinstance(training, list):
            raise ValueError("expected tuning array")
        report = qualify(
            frozen,
            *arms,
            provenance=json.loads(args.provenance.read_bytes()) if args.provenance else None,
            training=training,
            rank_only=args.rank_only,
        )
        report["tuning_sha256"] = hashlib.sha256(tuning).hexdigest()
        report["binary_sha256"] = [arm.get("binary_sha256") for arm in arms]
    except (ValueError, TypeError, KeyError, OSError, AttributeError, IndexError) as err:
        parser.error(f"invalid qualification input ({type(err).__name__})")
    print(json.dumps(report, indent=2, sort_keys=True, allow_nan=False))
    return {"qualified": 0, "rejected-regression": 2, "inconclusive": 3}[report["status"]]


if __name__ == "__main__":
    raise SystemExit(main())
