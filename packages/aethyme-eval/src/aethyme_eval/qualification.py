"""Fail-closed, offline qualification for frozen eval improvements."""

from __future__ import annotations

import hashlib
import json
import math
import statistics
from typing import Any

from .qualification_stats import paired_mean_interval

SCHEMA = "aethyme-eval-qualification-v1"
LOCK_SCHEMA = "aethyme-eval-baseline-lock-v1"


def canonical_sha256(value: Any) -> str:
    """Hash canonical JSON so a baseline or policy change invalidates its lock."""
    payload = json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"), allow_nan=False)
    return hashlib.sha256(payload.encode("utf-8")).hexdigest()


def freeze_baseline(baseline: dict[str, Any], policy: dict[str, Any]) -> dict[str, Any]:
    """Create the immutable comparison lock before proposing a candidate."""
    if not isinstance(baseline, dict) or not isinstance(policy, dict):
        raise ValueError("baseline and policy must be JSON objects")
    if baseline.get("schema_version") != "aethyme-eval-run-v1":
        raise ValueError("unsupported baseline schema")
    for key in ("run_id", "revision", "binary_version", "source_result_schema", "fixture_set_sha256", "label_manifest_sha256", "host_cache"):
        if not isinstance(baseline.get(key), str) or not baseline[key]:
            raise ValueError(f"baseline requires non-empty {key}")
    if not isinstance(baseline.get("repo_heads"), dict) or not baseline["repo_heads"]:
        raise ValueError("baseline requires repository head identities")
    samples = baseline.get("samples")
    if not isinstance(samples, list) or not samples:
        raise ValueError("baseline samples must be a non-empty list")
    identifiers = []
    for sample in samples:
        if not isinstance(sample, dict) or not isinstance(sample.get("id"), str) or not sample["id"]:
            raise ValueError("baseline samples require string ids")
        identifiers.append(sample["id"])
    if len(identifiers) != len(set(identifiers)):
        raise ValueError("baseline sample ids must be unique")
    if not isinstance(policy.get("policy_id"), str) or not policy["policy_id"]:
        raise ValueError("policy requires a non-empty policy_id")
    if not isinstance(policy.get("minimum_samples"), int) or isinstance(policy["minimum_samples"], bool) or policy["minimum_samples"] < 1:
        raise ValueError("policy minimum_samples must be a positive integer")
    for key in ("minimum_quality_gain", "max_quality_regression", "max_cost_ratio", "max_latency_ratio"):
        value = policy.get(key)
        if not isinstance(value, (int, float)) or isinstance(value, bool) or not math.isfinite(value):
            raise ValueError(f"policy requires finite {key}")
    if policy["minimum_quality_gain"] < 0 or policy["max_quality_regression"] < 0:
        raise ValueError("quality thresholds must be non-negative")
    if policy["minimum_quality_gain"] > 1 or policy["max_quality_regression"] > 1:
        raise ValueError("quality thresholds must be in [0, 1]")
    if policy["max_cost_ratio"] < 1 or policy["max_latency_ratio"] < 1:
        raise ValueError("resource ratio limits must be at least 1")
    if not isinstance(policy.get("bootstrap_seed"), int) or isinstance(policy["bootstrap_seed"], bool):
        raise ValueError("policy bootstrap_seed must be an integer")
    if not isinstance(policy.get("bootstrap_replicates"), int) or policy["bootstrap_replicates"] < 100:
        raise ValueError("policy bootstrap_replicates must be at least 100")
    return {
        "schema_version": LOCK_SCHEMA,
        "baseline_sha256": canonical_sha256(baseline),
        "policy_sha256": canonical_sha256(policy),
        "fixture_set_sha256": baseline["fixture_set_sha256"],
        "label_manifest_sha256": baseline["label_manifest_sha256"],
        "baseline_run_id": baseline["run_id"],
        "baseline_revision": baseline["revision"],
        "baseline_binary_version": baseline["binary_version"],
        "sample_ids": sorted(identifiers),
        "sample_count": len(identifiers),
    }


def qualify_candidate(
    lock: dict[str, Any],
    baseline: dict[str, Any],
    candidate: dict[str, Any],
    policy: dict[str, Any],
    label_provenance: dict[str, Any],
) -> dict[str, Any]:
    """Compare paired samples and refuse promotion when evidence is not qualified."""
    if not all(isinstance(item, dict) for item in (lock, baseline, candidate, policy, label_provenance)):
        return {"schema_version": SCHEMA, "classification": "inconclusive", "accepted": False, "reasons": ["evidence must be JSON objects"]}
    try:
        frozen_now = freeze_baseline(baseline, policy)
    except (TypeError, ValueError) as error:
        return {"schema_version": SCHEMA, "classification": "inconclusive", "accepted": False, "reasons": [str(error)]}

    reasons: list[str] = []
    if lock.get("schema_version") != LOCK_SCHEMA or lock != frozen_now:
        reasons.append("baseline or threshold policy changed after freeze")
    if candidate.get("schema_version") != baseline.get("schema_version") or candidate.get("source_result_schema") != baseline.get("source_result_schema"):
        reasons.append("candidate schema differs from frozen baseline")
    if candidate.get("repo_heads") != baseline.get("repo_heads"):
        reasons.append("candidate repository heads differ from frozen baseline")
    if candidate.get("host_cache") != baseline.get("host_cache"):
        reasons.append("candidate cache mode differs from frozen baseline")
    for key in ("run_id", "revision", "binary_version"):
        if not isinstance(candidate.get(key), str) or not candidate[key]:
            reasons.append(f"candidate requires non-empty {key}")
    if candidate.get("fixture_set_sha256") != lock.get("fixture_set_sha256"):
        reasons.append("candidate fixture identity differs from frozen baseline")
    if candidate.get("label_manifest_sha256") != lock.get("label_manifest_sha256"):
        reasons.append("candidate label manifest differs from frozen baseline")

    labels_verified = independent_labels(label_provenance, lock.get("label_manifest_sha256"))

    base_samples = baseline.get("samples")
    new_samples = candidate.get("samples")
    if not isinstance(base_samples, list) or not isinstance(new_samples, list):
        reasons.append("baseline and candidate require sample lists")
        base_samples = []
        new_samples = []
    sample_maps: list[dict[str, dict[str, Any]]] = []
    for samples in (base_samples, new_samples):
        indexed: dict[str, dict[str, Any]] = {}
        for sample in samples:
            if not isinstance(sample, dict) or not isinstance(sample.get("id"), str) or not sample["id"]:
                reasons.append("every sample requires a non-empty string id")
                continue
            if sample["id"] in indexed:
                reasons.append("sample ids must be unique")
                continue
            values = [sample.get("quality"), sample.get("cost"), sample.get("latency_ms")]
            if any(not isinstance(value, (int, float)) or isinstance(value, bool) or not math.isfinite(value) for value in values):
                reasons.append("sample quality, cost, and latency_ms must be finite numbers")
                continue
            if any(value < 0 for value in values) or sample["quality"] > 1:
                reasons.append("sample metrics must be non-negative and quality must be in [0, 1]")
                continue
            indexed[sample["id"]] = sample
        sample_maps.append(indexed)

    base_map, candidate_map = sample_maps
    if sorted(base_map) != lock.get("sample_ids") or sorted(candidate_map) != lock.get("sample_ids"):
        reasons.append("candidate must contain exactly the frozen baseline sample ids")
    minimum_samples = policy["minimum_samples"]
    if len(base_map) < minimum_samples:
        reasons.append(f"only {len(base_map)} paired samples; policy requires {minimum_samples}")
    if reasons:
        return {
            "schema_version": SCHEMA,
            "classification": "inconclusive",
            "accepted": False,
            "reasons": reasons,
            "evidence": {
                "baseline_run_id": baseline.get("run_id"),
                "candidate_run_id": candidate.get("run_id"),
                "baseline_revision": baseline.get("revision"),
                "candidate_revision": candidate.get("revision"),
                "baseline_binary_version": baseline.get("binary_version"),
                "candidate_binary_version": candidate.get("binary_version"),
                "source_result_schema": baseline.get("source_result_schema"),
                "host_cache": baseline.get("host_cache"),
                "repository_heads": baseline.get("repo_heads"),
                "baseline_result_artifact_sha256": baseline.get("result_artifact_sha256"),
                "candidate_result_artifact_sha256": candidate.get("result_artifact_sha256"),
                "baseline_sha256": lock.get("baseline_sha256"),
                "policy_sha256": lock.get("policy_sha256"),
                "fixture_set_sha256": lock.get("fixture_set_sha256"),
                "label_manifest_sha256": lock.get("label_manifest_sha256"),
                "paired_sample_count": len(set(base_map) & set(candidate_map)),
                "label_provenance_status": label_provenance.get("status"),
            },
        }

    differences = [float(candidate_map[key]["quality"]) - float(base_map[key]["quality"]) for key in lock["sample_ids"]]
    quality_interval = paired_mean_interval(
        differences,
        seed=policy["bootstrap_seed"],
        replicates=policy["bootstrap_replicates"],
    )
    cost_base = float(statistics.median(float(row["cost"]) for row in base_map.values()))
    cost_candidate = float(statistics.median(float(row["cost"]) for row in candidate_map.values()))
    latency_base = float(statistics.median(float(row["latency_ms"]) for row in base_map.values()))
    latency_candidate = float(statistics.median(float(row["latency_ms"]) for row in candidate_map.values()))
    cost_ratio = cost_candidate / cost_base if cost_base > 0 else None
    latency_ratio = latency_candidate / latency_base if latency_base > 0 else None
    report: dict[str, Any] = {
        "schema_version": SCHEMA,
        "classification": "inconclusive",
        "accepted": False,
        "reasons": [],
        "evidence": {
            "baseline_run_id": baseline["run_id"],
            "candidate_run_id": candidate["run_id"],
            "baseline_revision": baseline["revision"],
            "candidate_revision": candidate["revision"],
            "baseline_binary_version": baseline["binary_version"],
            "candidate_binary_version": candidate["binary_version"],
            "baseline_schema_version": baseline["schema_version"],
            "candidate_schema_version": candidate["schema_version"],
            "source_result_schema": baseline["source_result_schema"],
            "host_cache": baseline["host_cache"],
            "repository_heads": baseline["repo_heads"],
            "baseline_result_artifact_sha256": baseline.get("result_artifact_sha256"),
            "candidate_result_artifact_sha256": candidate.get("result_artifact_sha256"),
            "policy_id": policy["policy_id"],
            "baseline_sha256": lock["baseline_sha256"],
            "policy_sha256": lock["policy_sha256"],
            "fixture_set_sha256": lock["fixture_set_sha256"],
            "label_manifest_sha256": lock["label_manifest_sha256"],
            "label_attestation_sha256": label_provenance.get("attestation_sha256"),
            "paired_sample_count": len(differences),
            "label_provenance_status": label_provenance.get("status"),
        },
        "metrics": {
            "quality": {
                **quality_interval,
                "baseline_hits": sum(float(row["quality"]) > 0 for row in base_map.values()),
                "candidate_hits": sum(float(row["quality"]) > 0 for row in candidate_map.values()),
                "baseline_rate": statistics.fmean(float(row["quality"]) for row in base_map.values()),
                "candidate_rate": statistics.fmean(float(row["quality"]) for row in candidate_map.values()),
                "paired_wins": sum(delta > 0 for delta in differences),
                "paired_losses": sum(delta < 0 for delta in differences),
                "paired_ties": sum(delta == 0 for delta in differences),
            },
            "cost": {"baseline_median": cost_base, "candidate_median": cost_candidate, "ratio": cost_ratio},
            "latency_ms": {
                "baseline_median": latency_base,
                "candidate_median": latency_candidate,
                "ratio": latency_ratio,
            },
        },
    }
    low, high = quality_interval["ci95"]
    if cost_base <= 0 or latency_base <= 0:
        report["reasons"] = ["zero baseline cost or latency prevents a valid resource ratio"]
    elif not labels_verified:
        report["reasons"] = ["independent human label provenance is not established"]
    elif high < -float(policy["max_quality_regression"]):
        report["classification"] = "rejected-regression"
        report["reasons"] = ["candidate quality fell beyond the allowed regression"]
    elif cost_ratio is not None and cost_ratio > float(policy["max_cost_ratio"]):
        report["classification"] = "rejected-regression"
        report["reasons"] = ["candidate cost rose beyond the frozen limit"]
    elif latency_ratio is not None and latency_ratio > float(policy["max_latency_ratio"]):
        report["classification"] = "rejected-regression"
        report["reasons"] = ["candidate latency rose beyond the frozen limit"]
    elif low >= float(policy["minimum_quality_gain"]):
        report["classification"] = "gain"
        report["accepted"] = True
        report["reasons"] = ["pre-registered quality gain passed resource regression limits"]
    else:
        report["reasons"] = ["paired confidence interval does not clear the pre-registered gain threshold"]
    return report


def independent_labels(label_provenance: dict[str, Any], manifest_sha256: str | None) -> bool:
    """Check declared review provenance. Authenticate the external attestation separately."""
    reviewers = label_provenance.get("reviewers")
    normalized_reviewers = {
        name.strip().casefold() for name in reviewers if isinstance(name, str) and name.strip()
    } if isinstance(reviewers, list) else set()
    return (
        label_provenance.get("status") == "independent-human-reviewed"
        and label_provenance.get("independent") is True
        and label_provenance.get("blinded") is True
        and label_provenance.get("agent_generated") is False
        and len(normalized_reviewers) >= 2
        and label_provenance.get("manifest_sha256") == manifest_sha256
        and isinstance(label_provenance.get("attestation_sha256"), str)
        and len(label_provenance["attestation_sha256"]) == 64
    )
