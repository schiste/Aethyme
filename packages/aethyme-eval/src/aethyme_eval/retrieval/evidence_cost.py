"""Measure replay costs under the same frozen token prices for both arms."""

from . import ratio

KEYS = ("uncached_input", "cached_input", "output")
TARIFF = "nanousd_per_token"


def check_vector(value):
    if (
        not isinstance(value, dict)
        or set(value) != set(KEYS)
        or any(type(n) is not int or not 0 <= n < 2**63 for n in value.values())
    ):
        raise ValueError("invalid token or price breakdown")


def check_usage(result):
    if "usage" not in result:
        return
    check_vector(result["usage"])
    if sum(result["usage"].values()) != result.get("tokens"):
        raise ValueError("usage does not reconcile to total tokens")


def totals(rows, index, prices):
    usage = {k: sum(pair[index]["usage"][k] for pair in rows) for k in KEYS}
    passed = sum(pair[index]["verdict"] == "passed" for pair in rows)
    # Include failed attempts in the numerator. Do not invent a free run.
    cost = sum(usage[k] * prices[k] for k in KEYS) if rows and prices else None
    return {
        "tokens": usage if rows else None,
        "verified": passed,
        "nanousd": cost,
        "nanousd_per_verified_success": ratio(cost, passed) if cost is not None else None,
    }


def paired_cost(tasks, token_rows):
    rows = [pair for pair in token_rows if all("usage" in item for item in pair)]
    prices = tasks[0].get(TARIFF) if tasks else None
    return {
        "known_pairs": len(rows),
        "unmeasured_pairs": len(tasks) - len(rows),
        TARIFF: prices,
        "off": totals(rows, 0, prices),
        "candidate": totals(rows, 1, prices),
    }
