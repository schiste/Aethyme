"""Select development workflows, independently sample audits, and compare with a full suite."""

import argparse
import json
from pathlib import Path

from .audit_sample_metrics import results_by_group, summarize
from .audit_sample_selection import inventory, random_audit, select
from .review_gate_schema import digest


def selection(inventory_bytes, budget, seed):
    groups = inventory(json.loads(inventory_bytes))
    return {
        "inventory_sha256": digest(inventory_bytes),
        "seed": seed,
        "budget": budget,
        "selected": select(groups, budget, seed),
    }


def audit_plan(inventory_bytes, results_bytes, size, seed):
    groups = inventory(json.loads(inventory_bytes))
    results = results_by_group(json.loads(results_bytes), groups)
    # Pin only fields available before human judgment. Later adjudication may fill human_success.
    predictions = {group: row["judge_success"] for group, row in results.items()}
    prediction_bytes = json.dumps(predictions, sort_keys=True).encode()
    return {
        "inventory_sha256": digest(inventory_bytes),
        "predictions_sha256": digest(prediction_bytes),
        "seed": seed,
        "size_per_workflow_and_prediction": size,
        "random_audit": random_audit(groups, results, size, seed),
    }


def assess(inventory_bytes, selection_bytes, audit_bytes, results_bytes):
    groups = inventory(json.loads(inventory_bytes))
    selection_record, audit_record = map(json.loads, (selection_bytes, audit_bytes))
    if selection_record != selection(
        inventory_bytes, selection_record["budget"], selection_record["seed"]
    ) or audit_record != audit_plan(
        inventory_bytes,
        results_bytes,
        audit_record["size_per_workflow_and_prediction"],
        audit_record["seed"],
    ):
        raise ValueError("selection or audit plan mismatch")
    results = results_by_group(json.loads(results_bytes), groups)
    selected, audit = set(selection_record["selected"]), set(audit_record["random_audit"])
    if any(results[group]["shortcut_regression"] is not None for group in set(groups) - selected):
        raise ValueError("shortcut result exists outside selected population")
    slices = summarize(groups, results, selected, audit)
    total = slices["all"]
    return {
        "inventory_sha256": digest(inventory_bytes),
        "selection_sha256": digest(selection_bytes),
        "audit_sha256": digest(audit_bytes),
        "results_sha256": digest(results_bytes),
        "shortcut_disabled": total["critical_misses"] > 0,
        "full_suite_complete": total["full_suite_unknown"] == 0,
        "slices": slices,
        "release_authorized": False,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)
    for name in ("select", "audit", "assess"):
        subparser = subparsers.add_parser(name)
        subparser.add_argument("inventory", type=Path)
        if name != "assess":
            subparser.add_argument("--seed", required=True, type=int)
            subparser.add_argument(
                "--budget" if name == "select" else "--audit-size", required=True, type=int
            )
        if name == "assess":
            subparser.add_argument("selection", type=Path)
            subparser.add_argument("audit", type=Path)
        if name != "select":
            subparser.add_argument("results", type=Path)
    args = parser.parse_args()
    try:
        frozen = args.inventory.read_bytes()
        if args.command == "select":
            report = selection(frozen, args.budget, args.seed)
        elif args.command == "audit":
            report = audit_plan(frozen, args.results.read_bytes(), args.audit_size, args.seed)
        else:
            report = assess(
                frozen,
                args.selection.read_bytes(),
                args.audit.read_bytes(),
                args.results.read_bytes(),
            )
    except (ValueError, KeyError, TypeError, OSError):
        parser.exit(2, "invalid development sampling evidence\n")
    print(json.dumps(report, sort_keys=True, indent=2))
    return 1 if report.get("shortcut_disabled") else 0


if __name__ == "__main__":
    raise SystemExit(main())
