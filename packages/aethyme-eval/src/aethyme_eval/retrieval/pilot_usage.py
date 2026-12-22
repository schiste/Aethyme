"""Reconcile independently inventoried host turns against an offline usage export."""

import argparse
import hashlib
import json
from collections import defaultdict
from pathlib import Path

from .evidence_cost import KEYS, TARIFF
from .pilot_usage_schema import CHARGES, TURN_KEYS, parse_inventory, parse_observed


def summarize_invocation(item, records, claimed):
    pins = item["pins"]
    missing = duplicate = mismatched = 0
    valid = []
    for expected in item["turns"]:
        actual = records.get(expected["turn_id"], [])
        if not actual:
            missing += 1
        elif len(actual) != 1:
            duplicate += len(actual) - 1
        elif actual[0]["pins"] != pins or any(actual[0][key] != expected[key] for key in TURN_KEYS):
            mismatched += 1
        else:
            valid.append(actual[0])
    expected_ids = {turn["turn_id"] for turn in item["turns"]}
    unexpected = sum(row["turn_id"] not in expected_ids for row in claimed)
    complete = not (missing or duplicate or mismatched or unexpected)
    usage = (
        {
            "uncached_input": sum(
                row["input_tokens"] - row["cached_input_tokens"] for row in valid
            ),
            "cached_input": sum(row["cached_input_tokens"] for row in valid),
            "output": sum(row["output_tokens"] for row in valid),
        }
        if complete
        else None
    )
    tokens = sum(usage.values()) if complete else None
    charges = {}
    for key in CHARGES:
        known = [row[key] for row in valid if row[key] is not None] if complete else []
        charges[key] = sum(known) if complete and len(known) == len(valid) else None
        charges[f"known_{key}"] = sum(known)
        charges[f"turns_with_known_{key}"] = len(known)
    return {
        "pins": pins,
        TARIFF: item[TARIFF],
        "expected_turns": len(item["turns"]),
        "missing_turns": missing,
        "duplicate_records": duplicate,
        "mismatched_turns": mismatched,
        "unexpected_records": unexpected,
        "usage_complete": complete,
        "usage": usage,
        "tokens": tokens,
        "within_budget": tokens <= pins["budget"] if complete else None,
        "estimated_token_nanousd": sum(usage[key] * item[TARIFF][key] for key in KEYS)
        if complete
        else None,
        **charges,
    }


def reconcile(inventory, observed, expected_sha256):
    actual_sha256 = hashlib.sha256(inventory).hexdigest()
    if actual_sha256 != expected_sha256:
        raise ValueError("independent inventory digest mismatch")
    expected = parse_inventory(inventory)
    exported = parse_observed(observed)
    records = defaultdict(list)
    claimed = defaultdict(list)
    for row in exported:
        records[row["turn_id"]].append(row)
        claimed[row["pins"]["invocation_id"]].append(row)
    expected_ids = {turn["turn_id"] for item in expected.values() for turn in item["turns"]}
    unexpected = sum(len(rows) for key, rows in records.items() if key not in expected_ids)
    invocations = {
        ident: summarize_invocation(item, records, claimed[ident])
        for ident, item in expected.items()
    }
    known = [row for row in invocations.values() if row["usage_complete"]]
    usage_complete = len(known) == len(expected) and unexpected == 0
    known_usage = {key: sum(row["usage"][key] for row in known) for key in KEYS}
    known_modeled = sum(row["estimated_token_nanousd"] for row in known)
    charges = {}
    for key in CHARGES:
        known_cost = sum(row[f"known_{key}"] for row in known)
        cost_complete = usage_complete and all(row[key] is not None for row in known)
        charges[key] = known_cost if cost_complete else None
        charges[f"known_{key}"] = known_cost
        charges[f"{key}_complete"] = cost_complete
        charges[f"turns_with_known_{key}"] = sum(row[f"turns_with_known_{key}"] for row in known)
    return {
        "schema": "aethyme-pilot-usage-reconciliation/v1",
        "inventory_sha256": actual_sha256,
        "observations_sha256": hashlib.sha256(observed).hexdigest(),
        "invocations": invocations,
        "observed_records": len(exported),
        "unexpected_records": unexpected,
        "accounting": {
            "invocations_with_unknown_usage": len(expected) - len(known),
            "total_usage_complete": usage_complete,
            "known_usage": known_usage,
            "total_usage": known_usage if usage_complete else None,
            "known_tokens": sum(known_usage.values()),
            "total_tokens": sum(known_usage.values()) if usage_complete else None,
            "known_estimated_token_nanousd": known_modeled,
            "estimated_token_nanousd": known_modeled if usage_complete else None,
            "all_within_budget": all(row["within_budget"] for row in known)
            if usage_complete
            else None,
            **charges,
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inventory", type=Path)
    parser.add_argument("observations", type=Path)
    parser.add_argument("--inventory-sha256", required=True, help="independently pinned SHA-256")
    args = parser.parse_args()
    try:
        report = reconcile(
            args.inventory.read_bytes(),
            args.observations.read_bytes(),
            args.inventory_sha256,
        )
    except (OSError, ValueError, TypeError, RecursionError, OverflowError):
        parser.error("invalid usage export or inventory pin")
    print(json.dumps(report, sort_keys=True, allow_nan=False))
    if not report["accounting"]["all_within_budget"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
