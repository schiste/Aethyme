"""Offline evaluation on independently adjudicated change timelines."""

from collections import Counter, defaultdict

STAGES = (
    "classification",
    "relationship",
    "retrieval",
    "collision",
    "block",
    "update",
    "distillation",
)


def rate(n, d):
    return n / d if d else None


def confusion(count):
    tp, fp, fn = count["tp"], count["fp"], count["fn"]
    return {
        "tp": tp,
        "fp": fp,
        "fn": fn,
        "tn": count["tn"],
        "precision": rate(tp, tp + fp),
        "recall": rate(tp, tp + fn),
        "f1": rate(2 * tp, 2 * tp + fp + fn),
        "unknown": count["unknown"],
        "coverage": rate(tp + fp + fn + count["tn"], sum(count.values())),
    }


def evaluate(events, predictions):
    seen = set()
    by_class = defaultdict(Counter)
    totals = defaultdict(Counter)
    first = Counter()
    quality = Counter()
    for event in events:
        key = event["id"]
        if key in seen:
            raise ValueError("duplicate event")
        seen.add(key)
        facts = event["labels"]
        result = predictions.get(key, {})
        observed = result.get("stages", {})
        if facts.keys() != set(STAGES) or observed.keys() - facts.keys():
            raise ValueError("stage mismatch")
        if event["edit_policy"] not in ("required", "noop", "forbidden", None):
            raise ValueError("policy")
        if event["edit_policy"] is not None and facts["update"] is not (
            event["edit_policy"] == "required"
        ):
            raise ValueError("inconsistent edit")
        missed = False
        incomplete = False
        for stage in STAGES:
            expected, actual = facts[stage], observed.get(stage)
            if any(v is not None and type(v) is not bool for v in [expected, actual]):
                raise ValueError("invalid stage")
            if expected is None or actual is None:
                verdict = "unknown"
                incomplete = True
            else:
                verdict = ("t" if expected == actual else "f") + ("p" if actual else "n")
                if expected != actual and not missed:
                    first["unknown" if incomplete else stage] += 1
                    missed = True
            totals[stage][verdict] += 1
            by_class[(stage, event["resource_class"])][verdict] += 1
        quality["unjudged"] += int(None in facts.values())
        quality["unresolved"] += int(any(observed.get(stage) is None for stage in STAGES))
        quality["complete"] += int(not incomplete)
        if observed.get("update") and event["edit_policy"]:
            quality["edits"] += 1
            quality["redundant"] += int(event["edit_policy"] == "noop")
            quality["forbidden"] += int(event["edit_policy"] == "forbidden")
        used = result.get("used_context")
        stale = event["stale_context"]
        if any(
            items is not None
            and (not isinstance(items, list) or not all(isinstance(item, str) for item in items))
            for items in (used, stale)
        ):
            raise ValueError("invalid context inventory")
        stale_use = None if used is None or stale is None else bool(set(used).intersection(stale))
        for field, value in (
            ("stale_context", stale_use),
            ("reviewer_correction", event["reviewer_correction"]),
        ):
            if type(value) is bool:
                quality[field + "_judged"] += 1
                quality[field] += int(value)
            elif value is not None:
                raise ValueError("invalid adjudication")
    if predictions.keys() - seen or not seen:
        raise ValueError("unmatched event")
    return {
        "events": len(seen),
        "coverage": quality["complete"] / len(seen),
        "counts": quality,
        "stages": {stage: confusion(c) for stage, c in totals.items()},
        "classes": {
            stage: {resource: confusion(c) for (s, resource), c in by_class.items() if stage == s}
            for stage in STAGES
        },
        "first_error": first,
        "false_blocks": totals["block"]["fp"],
        "missed_violations": totals["block"]["fn"],
        "redundant_edit_rate": rate(quality["redundant"], quality["edits"]),
        "stale_context_rate": rate(quality["stale_context"], quality["stale_context_judged"]),
        "reviewer_correction_rate": rate(
            quality["reviewer_correction"], quality["reviewer_correction_judged"]
        ),
        "durable_recall": confusion(totals["distillation"])["recall"],
    }
