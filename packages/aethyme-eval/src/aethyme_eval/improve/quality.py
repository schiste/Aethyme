"""Conservative paired retrieval checks. Never expose slice names in the ledger."""

import math

GUARDS = ("recall", "precision", "unsafe")


def bounded(value):
    return type(value) in (int, float) and -1 <= value <= 1 and math.isfinite(value)


def measure(row):
    if not isinstance(row, dict):
        return None
    n, missing = row.get("n"), row.get("unknown")
    if type(n) is not int or type(missing) is not int or min(n, missing) < 0:
        return None
    delta = row.get("delta")
    if (n and not bounded(delta)) or (not n and delta is not None):
        return None
    ci = row.get("ci95")
    if ci is not None and (
        not isinstance(ci, list) or len(ci) != 2 or not all(map(bounded, ci)) or ci[0] > ci[1]
    ):
        return None
    return {"n": n, "unknown": missing, "delta": delta, "ci95": ci}


def verdict(name, row):
    if row is None or row["n"] < 30 or row["ci95"] is None:
        return "unknown"
    low, high = row["ci95"]
    delta = row["delta"]
    if name == "unsafe":
        low, high, delta = -high, -low, -delta
    if high < 0:
        return "regressed"
    if low < 0 or delta < 0 or row["unknown"]:
        return "unknown"
    return "clear"


def assess(retrieval):
    quality = {key: measure(retrieval["all"].get(key)) for key in GUARDS}
    decisions = {verdict(key, row) for key, row in quality.items()}
    slices = 0
    unknown = "unknown" in decisions
    for name, metrics in retrieval.items():
        if name != "all":
            outcomes = {verdict(key, measure(metrics.get(key))) for key in GUARDS}
            slices += int("regressed" in outcomes)
            unknown |= "unknown" in outcomes
    return quality, slices, unknown, bool(slices or "regressed" in decisions)
