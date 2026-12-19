"""Frozen inputs and structural guard for Knowledge R9 matrix v1."""

from __future__ import annotations

import re
from typing import Any

MATRIX_SCHEMA = "aethyme.knowledge.r9-acceptance-matrix/v1"
EVIDENCE_SCHEMA = "aethyme.knowledge.r9-acceptance-evidence/v1"
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
GATE_ISSUES = {
    "M0": 2449,
    "M1": 2450,
    "K2": 2451,
    "K3": 2452,
    "K4": 2453,
    "K5": 2454,
    "K6": 2455,
    "K7": 2456,
    "C8": 2457,
    "R9.1": 2493,
    "R9.2": 2494,
    "R9.3": 2495,
    "R9.4": 2496,
}
GATE_CHILDREN = ["2492", "Aeptus/chau7#480", "Aeptus/chau7#481", "Aeptus/chau7#482", "Aeptus/chau7#483"]
PACKAGE_IDS = ("aethyme", "chau7")
PACKAGE_IDENTITY_FIELDS = {
    "aethyme": ["cli_version", "engine_version", "artifact_sha256", "schema_version"],
    "chau7": ["version", "artifact_sha256", "consumer_contract_version"],
}
COHORT_TARGETS = {
    "discovery_only": "advisory",
    "advisory": "governed",
    "governed": "default_enablement",
}
SCENARIO_LOADS = {
    "offline_operation": ("fixture", 1),
    "public_private_separation": ("fixture", 1),
    "realistic_agent_tasks": ("fixture", 1),
    "documentation_impact": ("fixture", 1),
    "ci_selection_fallback": ("fixture", 1),
    "interrupted_distillation": ("fixture", 1),
    "stale_authority": ("fixture", 1),
    "cross_worktree_isolation": ("fixture", 1),
    "hot_domains": ("fixture", 1),
    "active_agents_100": ("simulated", 100),
    "active_agents_250": ("simulated", 250),
    "active_agents_500": ("simulated", 500),
    "participants_1000": ("simulated", 1000),
    "constrained_cpu_memory_disk": ("fixture", 1),
    "quality_regression_rejected": ("fixture", 1),
    "inconclusive_comparison_blocked": ("fixture", 1),
    "partial_failure_stops": ("fixture", 1),
    "independent_actual_sessions": ("actual", 1),
}
SCENARIO_IDS = tuple(SCENARIO_LOADS)
THRESHOLDS = {
    "policy_version": "r9-thresholds-v1",
    "policy_status": "pending_human_signoff",
    "confidence_level": 0.95,
    "uncertainty_method": "paired_stratified_bootstrap",
    "minimum_paired_samples_per_slice": 30,
    "task_success_lower_delta_pp_min": 0.0,
    "required_evidence_recall_lower_delta_pp_min": 0.0,
    "latency_ratio_warn": 1.5,
    "latency_ratio_stop": 2.0,
    "token_ratio_warn": 1.25,
    "token_ratio_stop": 1.5,
    "cost_ratio_warn": 1.25,
    "cost_ratio_stop": 1.75,
    "duration_ratio_warn": 1.5,
    "duration_ratio_stop": 2.0,
    "quality_tradeoff_points": 5.0,
    "resource_ceiling_ratio": 1.0,
    "required_case_coverage_ppm_min": 1000000,
    "required_case_unknown_count_max": 0,
    "minimum_full_observation_windows_per_cohort": 1,
}


def validate_matrix(matrix: dict[str, Any]) -> list[str]:
    errors: list[str] = []
    expected_top = {
        "schema", "schema_version", "release", "required_gates", "runtime_packages",
        "cohorts", "required_scenarios", "thresholds", "promotion_policy",
    }
    if set(matrix) != expected_top:
        errors.append("matrix: fields do not match schema v1")
    if matrix.get("schema") != MATRIX_SCHEMA or type(matrix.get("schema_version")) is not int or matrix.get("schema_version") != 1:
        errors.append("matrix: unsupported schema or version")
    release = matrix.get("release")
    if not isinstance(release, dict) or release.get("parent_issue") != 2448 or release.get("package_issue") != 2458 or release.get("predecessor_gate") != "C8" or release.get("default_enabled") is not False:
        errors.append("matrix: release identity or disabled default is invalid")

    gates = matrix.get("required_gates")
    gate_rows = gates if isinstance(gates, list) else []
    if [row.get("id") for row in gate_rows if isinstance(row, dict)] != list(GATE_ISSUES):
        errors.append("matrix: required release gate inventory is incomplete or reordered")
    for row in gate_rows:
        if not isinstance(row, dict):
            errors.append("matrix: gate record must be an object")
            continue
        gate_id = row.get("id")
        expected_keys = {"id", "issue", "children"} if gate_id == "C8" else {"id", "issue"}
        if set(row) != expected_keys:
            errors.append(f"matrix: gate {gate_id!r} fields do not match schema v1")
        if not isinstance(gate_id, str) or GATE_ISSUES.get(gate_id) != row.get("issue"):
            errors.append(f"matrix: issue mapping is wrong for gate {gate_id!r}")
        if gate_id == "C8" and row.get("children") != GATE_CHILDREN:
            errors.append("matrix: C8 child issue inventory is incomplete or changed")

    packages = matrix.get("runtime_packages")
    package_rows = packages if isinstance(packages, list) else []
    if [row.get("id") for row in package_rows if isinstance(row, dict)] != list(PACKAGE_IDS):
        errors.append("matrix: runtime package inventory is incomplete or reordered")
    for row in package_rows:
        if not isinstance(row, dict):
            errors.append("matrix: runtime package record must be an object")
            continue
        package = row.get("id")
        if set(row) != {"id", "components", "identity_fields"}:
            errors.append(f"matrix: package {package!r} fields do not match schema v1")
        if not isinstance(package, str) or package not in PACKAGE_IDENTITY_FIELDS or row.get("identity_fields") != PACKAGE_IDENTITY_FIELDS.get(package):
            errors.append(f"matrix: package {package!r} identity fields are incomplete or changed")
        components = row.get("components")
        if not isinstance(components, list) or not components or any(not isinstance(value, str) or not value.strip() for value in components):
            errors.append(f"matrix: package {package!r} components are missing")
    cohorts = matrix.get("cohorts")
    cohort_rows = cohorts if isinstance(cohorts, list) else []
    if [(row.get("id"), row.get("promote_to")) for row in cohort_rows if isinstance(row, dict)] != list(COHORT_TARGETS.items()):
        errors.append("matrix: cohort order or promotion targets are invalid")
    expected_modes = {"discovery_only": "discovery-only", "advisory": "advisory", "governed": "governed"}
    for row in cohort_rows:
        if not isinstance(row, dict) or set(row) != {"id", "mode", "promote_to"}:
            errors.append("matrix: cohort record fields do not match schema v1")
        elif not isinstance(row.get("id"), str) or row.get("mode") != expected_modes.get(row.get("id")):
            errors.append(f"matrix: cohort mode is invalid for {row.get('id')!r}")
    if matrix.get("required_scenarios") != list(SCENARIO_IDS):
        errors.append("matrix: required scenario inventory is incomplete or reordered")

    thresholds = matrix.get("thresholds")
    if not isinstance(thresholds, dict):
        errors.append("matrix: threshold policy is missing")
    else:
        if set(thresholds) != set(THRESHOLDS) | {"notes"}:
            errors.append("matrix: threshold fields do not match schema v1")
        for key, expected in THRESHOLDS.items():
            value = thresholds.get(key)
            if type(value) is not type(expected) or value != expected:
                errors.append(f"matrix: threshold {key!r} differs from the frozen v1 policy")
        if not isinstance(thresholds.get("notes"), str) or not thresholds["notes"].strip():
            errors.append("matrix: threshold provenance note is missing")

    promotion = matrix.get("promotion_policy")
    expected_promotion = {
        "unknown_blocks": True,
        "all_required_gates_must_pass": True,
        "all_required_scenarios_must_pass": True,
        "each_package_cohort_pair_requires_promotion_evidence": True,
        "each_package_cohort_pair_requires_rollback_evidence": True,
        "rollback_required_before_next_cohort": True,
        "human_signoff_required": True,
        "automatic_rollout": False,
    }
    if promotion != expected_promotion:
        errors.append("matrix: fail-closed promotion policy differs from schema v1")
    return errors
