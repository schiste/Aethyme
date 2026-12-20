#!/usr/bin/env python3
"""Offline, read-only validator for the versioned R9 release matrix."""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import sys
from datetime import datetime
from pathlib import Path, PurePosixPath
from typing import Any
from r9_measurements import check_sequence, matches, measurement
from r9_acceptance_matrix import (
    COHORT_TARGETS,
    EVIDENCE_SCHEMA,
    GATE_ISSUES,
    MATRIX_SCHEMA,
    PACKAGE_IDS,
    SCENARIO_IDS,
    SCENARIO_LOADS,
    SHA256_RE,
    THRESHOLDS,
    validate_matrix,
)

MAX_JSON_BYTES = 1_048_576
MAX_EVIDENCE_BYTES = 2_097_152


def load_json(path: Path) -> tuple[dict[str, Any], bytes]:
    """Read one bounded, regular JSON file and reject duplicate object keys."""
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"not a regular non-symlink file: {path}")
    with path.open("rb") as source:
        raw = source.read(MAX_JSON_BYTES + 1)
    if len(raw) > MAX_JSON_BYTES:
        raise ValueError(f"JSON input exceeds {MAX_JSON_BYTES} bytes: {path}")

    def unique_object(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
        value: dict[str, Any] = {}
        for key, item in pairs:
            if key in value:
                raise ValueError(f"duplicate JSON key {key!r} in {path}")
            value[key] = item
        return value

    parsed = json.loads(raw.decode("utf-8"), object_pairs_hook=unique_object)
    if not isinstance(parsed, dict):
        raise ValueError(f"JSON top level must be an object: {path}")
    return parsed, raw


def validate_evidence(
    matrix: dict[str, Any],
    evidence: dict[str, Any],
    evidence_root: Path,
    matrix_sha256: str,
) -> list[str]:
    errors: list[str] = []
    expected_top = {
        "schema", "schema_version", "matrix_sha256", "gate_evidence", "scenario_evidence",
        "release_identities", "cohort_evidence", "policy_signoff",
    }
    if set(evidence) != expected_top:
        errors.append("evidence: fields do not match schema v1")
    if evidence.get("schema") != EVIDENCE_SCHEMA or type(evidence.get("schema_version")) is not int or evidence.get("schema_version") != 1:
        errors.append("evidence: unsupported schema or version")
    if evidence.get("matrix_sha256") != matrix_sha256:
        errors.append("evidence: matrix_sha256 does not match the exact matrix bytes")

    try:
        if evidence_root.is_symlink() or not evidence_root.is_dir():
            raise ValueError("evidence root must be a regular directory, not a symlink")
        root = evidence_root.resolve(strict=True)
    except (OSError, ValueError) as error:
        return errors + [f"evidence root: {error}"]

    def evidence_ref(ref: Any, label: str, expected=None) -> bool:
        if not isinstance(ref, dict) or set(ref) != {"path", "sha256"}:
            errors.append(f"{label}: evidence reference must contain only path and sha256")
            return False
        relative = ref.get("path")
        digest = ref.get("sha256")
        if not isinstance(relative, str) or not relative or "\\" in relative or "://" in relative:
            errors.append(f"{label}: evidence path must be a relative local path")
            return False
        path = PurePosixPath(relative)
        if path.is_absolute() or path.as_posix() != relative or any(part in ("", ".", "..") for part in path.parts):
            errors.append(f"{label}: evidence path escapes or is not canonical")
            return False
        if not isinstance(digest, str) or SHA256_RE.fullmatch(digest) is None:
            errors.append(f"{label}: evidence SHA-256 is invalid")
            return False
        candidate = root.joinpath(*path.parts)
        cursor = root
        for part in path.parts:
            cursor = cursor / part
            if cursor.is_symlink():
                errors.append(f"{label}: evidence path traverses a symlink")
                return False
        try:
            resolved = candidate.resolve(strict=True)
            resolved.relative_to(root)
            if not resolved.is_file() or resolved.stat().st_size > MAX_EVIDENCE_BYTES:
                raise ValueError("evidence must be a bounded regular file")
            with resolved.open("rb") as source:
                raw = source.read(MAX_EVIDENCE_BYTES + 1)
            if len(raw) > MAX_EVIDENCE_BYTES:
                raise ValueError("evidence exceeds size limit")
            actual = hashlib.sha256(raw).hexdigest()
        except (OSError, ValueError) as error:
            errors.append(f"{label}: evidence file unavailable or unsafe: {error}")
            return False
        if actual != digest:
            errors.append(f"{label}: evidence digest mismatch")
            return False
        if expected is not None and not matches(raw, expected):
            errors.append(f"{label}: measurement export does not match the manifest")
            return False
        return True

    def is_int(value: Any) -> bool:
        return type(value) is int

    def finite_number(value: Any) -> bool:
        if type(value) not in (int, float):
            return False
        try:
            return math.isfinite(value)
        except OverflowError:
            return False

    def timestamp(value: Any) -> datetime | None:
        if not isinstance(value, str):
            return None
        try:
            parsed = datetime.fromisoformat(value.replace("Z", "+00:00"))
        except ValueError:
            return None
        return parsed if parsed.tzinfo is not None else None

    thresholds = matrix.get("thresholds", {})
    required_gates = list(GATE_ISSUES)
    gate_evidence = evidence.get("gate_evidence")
    if not isinstance(gate_evidence, dict) or set(gate_evidence) != set(required_gates):
        errors.append("evidence: every required release gate must have exactly one record")
    else:
        for gate in required_gates:
            row = gate_evidence[gate]
            if not isinstance(row, dict) or set(row) != {"status", "evidence"}:
                errors.append(f"gate {gate}: fields do not match schema v1")
                continue
            if row.get("status") != "passed":
                errors.append(f"gate {gate}: status is unknown or not passed")
                continue
            evidence_ref(row.get("evidence"), f"gate {gate}")

    releases = evidence.get("release_identities")
    releases = releases if isinstance(releases, dict) else {}
    scenario_evidence = evidence.get("scenario_evidence")
    if not isinstance(scenario_evidence, dict) or set(scenario_evidence) != set(SCENARIO_IDS):
        errors.append("evidence: every required scenario must have exactly one record")
    else:
        for scenario in SCENARIO_IDS:
            row = scenario_evidence[scenario]
            required_fields = {"status", "load_class", "population", "samples", "unknown_count", "coverage_ppm", "evidence"}
            if not isinstance(row, dict) or set(row) != required_fields:
                errors.append(f"scenario {scenario}: fields do not match schema v1")
                continue
            if row.get("status") != "passed":
                errors.append(f"scenario {scenario}: status is unknown or not passed")
                continue
            expected_load, expected_population = SCENARIO_LOADS[scenario]
            if row.get("load_class") != expected_load or not is_int(row.get("population")) or row["population"] != expected_population:
                errors.append(f"scenario {scenario}: workload class or population is incorrect")
            if not is_int(row.get("samples")) or row["samples"] < expected_population:
                errors.append(f"scenario {scenario}: sample count is below required population")
            if not is_int(row.get("unknown_count")) or row["unknown_count"] != 0:
                errors.append(f"scenario {scenario}: required-case unknowns block acceptance")
            if not is_int(row.get("coverage_ppm")) or row["coverage_ppm"] != thresholds.get("required_case_coverage_ppm_min"):
                errors.append(f"scenario {scenario}: required-case coverage is incomplete")
            export = measurement(matrix_sha256, releases, {"scenario": scenario}, row)
            evidence_ref(row.get("evidence"), f"scenario {scenario}", export)

    identities = evidence.get("release_identities")
    if not isinstance(identities, dict) or set(identities) != set(PACKAGE_IDS):
        errors.append("evidence: release identity is required for Aethyme and Chau7")
        identities = {}
    for package in PACKAGE_IDS:
        identity = identities.get(package)
        if not isinstance(identity, dict):
            errors.append(f"package {package}: release identity is missing")
            continue
        required_fields = (
            ("cli_version", "engine_version", "schema_version", "artifact_sha256", "evidence")
            if package == "aethyme"
            else ("version", "consumer_contract_version", "artifact_sha256", "evidence")
        )
        if set(identity) != set(required_fields):
            errors.append(f"package {package}: release identity fields do not match schema v1")
        for field in required_fields:
            value = identity.get(field)
            if field == "evidence":
                evidence_ref(value, f"package {package} identity")
            elif field == "artifact_sha256":
                if not isinstance(value, str) or SHA256_RE.fullmatch(value) is None:
                    errors.append(f"package {package}: artifact SHA-256 is invalid")
            elif not isinstance(value, str) or not value.strip():
                errors.append(f"package {package}: {field} is unknown")

    cohort_rows = evidence.get("cohort_evidence")
    expected_pairs = {(package, cohort) for package in PACKAGE_IDS for cohort in COHORT_TARGETS}
    by_pair: dict[tuple[str, str], dict[str, Any]] = {}
    if not isinstance(cohort_rows, list):
        errors.append("evidence: package/cohort records must be an array")
        cohort_rows = []
    for index, row in enumerate(cohort_rows):
        label = f"cohort record {index}"
        if not isinstance(row, dict):
            errors.append(f"{label}: record must be an object")
            continue
        package, cohort = row.get("package"), row.get("cohort")
        if not isinstance(package, str) or not isinstance(cohort, str):
            errors.append(f"{label}: package and cohort identifiers must be strings")
            continue
        pair = (package, cohort)
        if pair not in expected_pairs:
            errors.append(f"{label}: unknown package/cohort pair")
            continue
        if pair in by_pair:
            errors.append(f"{label}: duplicate package/cohort pair")
            continue
        by_pair[pair] = row
        if set(row) != {"package", "cohort", "artifact_sha256", "observation", "promotion", "rollback", "stop_conditions_review"}:
            errors.append(f"{label}: fields do not match schema v1")
        identity = identities.get(package, {}) if isinstance(identities, dict) else {}
        if not isinstance(identity, dict):
            identity = {}
        if row.get("artifact_sha256") != identity.get("artifact_sha256"):
            errors.append(f"{label}: cohort artifact does not match the recorded release identity")

        observation = row.get("observation")
        observation_fields = {
            "window_id", "started_at", "ended_at", "full_windows", "actual_sessions", "paired_samples",
            "uncertainty_method",
            "confidence_level", "task_success_lower_delta_pp", "required_evidence_recall_lower_delta_pp",
            "p95_latency_ratio_upper", "p99_latency_ratio_upper", "token_ratio", "cost_ratio", "duration_ratio",
            "quality_gain_pp", "resource_profile_id", "resource_profile_evidence", "cpu_peak_ratio",
            "memory_peak_ratio", "disk_peak_ratio", "io_peak_ratio", "required_case_coverage_ppm",
            "required_case_unknown_count", "stop_conditions_triggered", "evidence",
        }
        if not isinstance(observation, dict) or set(observation) != observation_fields:
            errors.append(f"{label}: observation is incomplete or has unknown fields")
            observation = {}
        window_id = observation.get("window_id")
        started = timestamp(observation.get("started_at"))
        ended = timestamp(observation.get("ended_at"))
        if not isinstance(window_id, str) or not window_id.strip() or started is None or ended is None or ended <= started:
            errors.append(f"{label}: a valid complete observation window is required")
        if not is_int(observation.get("full_windows")) or observation["full_windows"] < thresholds.get("minimum_full_observation_windows_per_cohort", 1):
            errors.append(f"{label}: fewer than the required full observation windows")
        if not is_int(observation.get("actual_sessions")) or observation["actual_sessions"] <= 0:
            errors.append(f"{label}: actual independent session count must be positive")
        if not is_int(observation.get("paired_samples")) or observation["paired_samples"] < thresholds.get("minimum_paired_samples_per_slice", 30):
            errors.append(f"{label}: paired sample count is below the predeclared minimum")
        if observation.get("confidence_level") != thresholds.get("confidence_level"):
            errors.append(f"{label}: comparison uncertainty level differs from the matrix")
        if observation.get("uncertainty_method") != thresholds.get("uncertainty_method"):
            errors.append(f"{label}: uncertainty method differs from the matrix")

        noninferiority = (
            ("task_success_lower_delta_pp", "task_success_lower_delta_pp_min"),
            ("required_evidence_recall_lower_delta_pp", "required_evidence_recall_lower_delta_pp_min"),
        )
        for measure, threshold_key in noninferiority:
            value = observation.get(measure)
            if not finite_number(value) or value < thresholds.get(threshold_key, 0):
                errors.append(f"{label}: {measure} fails its non-inferiority threshold")
        quality_gain = observation.get("quality_gain_pp")
        if not finite_number(quality_gain):
            errors.append(f"{label}: quality gain is unknown")
            quality_gain = -math.inf
        for measure in ("p95_latency_ratio_upper", "p99_latency_ratio_upper"):
            value = observation.get(measure)
            if not finite_number(value) or value < 0 or value > thresholds.get("latency_ratio_stop", 2.0):
                errors.append(f"{label}: {measure} exceeds the stop threshold or is unknown")
        for measure, stop_key in (("token_ratio", "token_ratio_stop"), ("cost_ratio", "cost_ratio_stop"), ("duration_ratio", "duration_ratio_stop")):
            value = observation.get(measure)
            if not finite_number(value) or value < 0:
                errors.append(f"{label}: {measure} is unknown or invalid")
            elif value > thresholds.get(stop_key, math.inf) and quality_gain < thresholds.get("quality_tradeoff_points", math.inf):
                errors.append(f"{label}: {measure} exceeds the stop threshold without the required quality gain")

        profile_id = observation.get("resource_profile_id")
        if not isinstance(profile_id, str) or not profile_id.strip():
            errors.append(f"{label}: frozen host resource profile is missing")
        evidence_ref(observation.get("resource_profile_evidence"), f"{label} resource profile")
        for measure in ("cpu_peak_ratio", "memory_peak_ratio", "disk_peak_ratio", "io_peak_ratio"):
            value = observation.get(measure)
            if not finite_number(value) or value < 0 or value > thresholds.get("resource_ceiling_ratio", 1.0):
                errors.append(f"{label}: {measure} exceeds the frozen host ceiling or is unknown")
        if not is_int(observation.get("required_case_coverage_ppm")) or observation.get("required_case_coverage_ppm") != thresholds.get("required_case_coverage_ppm_min"):
            errors.append(f"{label}: required-case coverage is incomplete")
        if not is_int(observation.get("required_case_unknown_count")) or observation.get("required_case_unknown_count") != thresholds.get("required_case_unknown_count_max"):
            errors.append(f"{label}: required-case unknowns block promotion")
        if observation.get("stop_conditions_triggered") != []:
            errors.append(f"{label}: a stop condition was triggered")
        export = measurement(matrix_sha256, releases, {"package": package, "cohort": cohort}, observation)
        evidence_ref(observation.get("evidence"), f"{label} comparison", export)

        promotion = row.get("promotion")
        expected_target = COHORT_TARGETS[cohort]
        if not isinstance(promotion, dict) or set(promotion) != {"status", "target", "evidence"} or promotion.get("status") != "passed" or promotion.get("target") != expected_target:
            errors.append(f"{label}: promotion evidence is missing, unverified, or targets the wrong cohort")
        else:
            evidence_ref(promotion.get("evidence"), f"{label} promotion")
        rollback = row.get("rollback")
        if not isinstance(rollback, dict) or set(rollback) != {"status", "operator", "evidence"} or rollback.get("status") != "passed" or not isinstance(rollback.get("operator"), str) or not rollback.get("operator", "").strip():
            errors.append(f"{label}: exercised rollback and responsible operator are required")
        else:
            evidence_ref(rollback.get("evidence"), f"{label} rollback")
        stop_review = row.get("stop_conditions_review")
        if not isinstance(stop_review, dict) or set(stop_review) != {"status", "evidence"} or stop_review.get("status") != "passed":
            errors.append(f"{label}: stop-condition review is unknown or failed")
        else:
            evidence_ref(stop_review.get("evidence"), f"{label} stop review")

    if set(by_pair) != expected_pairs:
        errors.append("evidence: all Aethyme/Chau7 × discovery-only/advisory/governed pairs are required")
    windows = []
    for cohort in COHORT_TARGETS:
        aethyme_row = by_pair.get(("aethyme", cohort), {})
        chau7_row = by_pair.get(("chau7", cohort), {})
        left = aethyme_row.get("observation", {})
        right = chau7_row.get("observation", {})
        if not isinstance(left, dict):
            left = {}
        if not isinstance(right, dict):
            right = {}
        windows.append((cohort, left))
        keys = ("window_id", "started_at", "ended_at")
        if any(left.get(key) != right.get(key) for key in keys):
            errors.append(f"cohort {cohort}: Aethyme and Chau7 do not share the same matched observation window")

    check_sequence(windows, timestamp, errors)

    signoff = evidence.get("policy_signoff")
    if not isinstance(signoff, dict) or set(signoff) != {"status", "reviewer", "role", "signed_at", "matrix_sha256", "evidence"} or signoff.get("status") != "approved":
        errors.append("evidence: human approval of the exact threshold matrix is required")
    else:
        if not isinstance(signoff.get("reviewer"), str) or not signoff.get("reviewer", "").strip() or not isinstance(signoff.get("role"), str) or not signoff.get("role", "").strip():
            errors.append("evidence: policy sign-off reviewer and role are required")
        if timestamp(signoff.get("signed_at")) is None:
            errors.append("evidence: policy sign-off timestamp is invalid")
        if signoff.get("matrix_sha256") != matrix_sha256:
            errors.append("evidence: policy sign-off does not bind the exact matrix digest")
        evidence_ref(signoff.get("evidence"), "policy sign-off")
    return errors


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Validate R9 acceptance evidence offline; performs no rollout.")
    parser.add_argument("--matrix", type=Path, default=Path(__file__).resolve().parents[1] / "docs/architecture/r9-acceptance-matrix-v1.json")
    parser.add_argument("--evidence", type=Path, required=True, help="local evidence manifest JSON")
    parser.add_argument("--evidence-root", type=Path, required=True, help="root for digest-checked local evidence artifacts")
    args = parser.parse_args(argv)
    try:
        matrix, matrix_bytes = load_json(args.matrix)
        evidence, _ = load_json(args.evidence)
        matrix_digest = hashlib.sha256(matrix_bytes).hexdigest()
        errors = validate_matrix(matrix)
        if not errors:
            errors.extend(validate_evidence(matrix, evidence, args.evidence_root, matrix_digest))
    except (OSError, UnicodeError, json.JSONDecodeError, ValueError, TypeError, OverflowError, RecursionError) as error:
        errors = [str(error)]
        matrix_digest = None
    result = {
        "schema": "aethyme.knowledge.r9-acceptance-check/v1",
        "schema_version": 1,
        "matrix_sha256": matrix_digest,
        "ready_for_operator_review": not errors,
        "default_enabled": False,
        "rollout_performed": False,
        "errors": errors,
    }
    print(json.dumps(result, indent=2, sort_keys=True))
    return 0 if not errors else 2


if __name__ == "__main__":
    sys.exit(main())
