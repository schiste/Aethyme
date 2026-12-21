"""Offline R9 group-level paired diagnostics; no promotion decision."""

import argparse
import hashlib
import json
from pathlib import Path

from .release_pairs_input import METRICS, inventory_rows, pair_rows
from .release_pairs_stats import DRAWS, diagnose, summarize_metric

APPROVED_MATRIX_SHA256 = "8cb083c83a86e8c1a85c815451fe8348e345f2d3af735e6404d3eb020c751013"


def unique_keys(items):
    result = dict(items)
    if len(result) != len(items):
        raise ValueError("duplicate key in input")
    return result


def load(path):
    if path.is_symlink() or not path.is_file():
        raise ValueError("expected regular non-symlink input file")
    with path.open("rb") as stream:
        raw = stream.read(2_097_153)
    if len(raw) > 2_097_152:
        raise ValueError("input exceeds two MiB")
    value = json.loads(raw, object_pairs_hook=unique_keys)
    if not isinstance(value, dict):
        raise ValueError("input must be JSON object")
    return value, hashlib.sha256(raw).hexdigest()


def compare(matrix, matrix_digest, inventory, inventory_digest, pairs):
    if matrix_digest != APPROVED_MATRIX_SHA256:
        raise ValueError("matrix does not match approved R9 bytes")
    thresholds = matrix["thresholds"]
    minimum = thresholds["minimum_paired_samples_per_slice"]
    groups = inventory_rows(inventory, matrix_digest)
    observations = pair_rows(pairs, inventory_digest, groups)
    slices = {}
    for label in sorted(inventory["slices"]):
        rows = [
            (group, observations.get(ident))
            for ident, group in sorted(groups.items())
            if label in group["slices"]
        ]
        metrics = {
            metric: summarize_metric(rows, metric, inventory["seed"], minimum) for metric in METRICS
        }
        slices[label] = {"metrics": metrics, **diagnose(metrics, thresholds)}
    if not slices["all"]["metrics"]["recall"]["eligible"]:
        slices["all"]["unknown"].append("recall")
        if slices["all"]["status"] != "rejected":
            slices["all"]["status"] = "inconclusive"
    resources = {
        name: pairs["resource_peaks"][name] / ceiling
        if pairs["resource_peaks"][name] is not None
        else None
        for name, ceiling in inventory["resource_ceilings"].items()
    }
    rejected = any(row["status"] == "rejected" for row in slices.values()) or any(
        ratio is not None and ratio > thresholds["resource_ceiling_ratio"]
        for ratio in resources.values()
    )
    unknown = any(row["status"] == "inconclusive" for row in slices.values()) or any(
        ratio is None for ratio in resources.values()
    )
    return {
        "schema": "r9-pair-diagnostics/v1",
        "matrix_sha256": matrix_digest,
        "inventory_sha256": inventory_digest,
        "seed": inventory["seed"],
        "draws": DRAWS,
        "confidence_level": 0.95,
        "uncertainty_method": "paired_stratified_bootstrap",
        "expected_groups": len(groups),
        "observed_groups": len(observations),
        "resource_peak_ratios": resources,
        "slices": slices,
        "status": "rejected"
        if rejected
        else "inconclusive"
        if unknown
        else "qualifies_diagnostics",
        "promotion_authorized": False,
        "default_enabled": False,
        "rollout_performed": False,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("matrix", "inventory", "pairs"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    matrix, matrix_digest = load(args.matrix)
    inventory, inventory_digest = load(args.inventory)
    pairs, _ = load(args.pairs)
    report = compare(matrix, matrix_digest, inventory, inventory_digest, pairs)
    print(json.dumps(report, sort_keys=True, allow_nan=False))
    return 0 if report["status"] == "qualifies_diagnostics" else 2


if __name__ == "__main__":
    raise SystemExit(main())
