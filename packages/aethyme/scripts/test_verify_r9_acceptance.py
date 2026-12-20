"""Lightweight offline checks for the R9 acceptance gate."""

from __future__ import annotations

import copy
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPT_DIR))

from r9_acceptance_matrix import (  # noqa: E402
    COHORT_TARGETS,
    GATE_ISSUES,
    PACKAGE_IDS,
    SCENARIO_IDS,
    SCENARIO_LOADS,
    validate_matrix,
)
from r9_measurements import measurement  # noqa: E402
from verify_r9_acceptance import load_json, validate_evidence  # noqa: E402

PACKAGE_ROOT = SCRIPT_DIR.parent
MATRIX_PATH = PACKAGE_ROOT / "docs/architecture/r9-acceptance-matrix-v1.json"
TEMPLATE_PATH = PACKAGE_ROOT / "docs/architecture/r9-acceptance-evidence-template-v1.json"


def evidence_reference(root: Path) -> dict[str, str]:
    artifact = root / "proof.txt"
    artifact.write_text("synthetic test evidence\n", encoding="utf-8")
    return {"path": "proof.txt", "sha256": hashlib.sha256(artifact.read_bytes()).hexdigest()}


def passing_manifest(matrix_digest: str, root: Path) -> dict:
    proof = evidence_reference(root)
    evidence = json.loads(TEMPLATE_PATH.read_text(encoding="utf-8"))
    evidence["matrix_sha256"] = matrix_digest
    evidence["gate_evidence"] = {
        gate: {"status": "passed", "evidence": proof} for gate in GATE_ISSUES
    }
    evidence["scenario_evidence"] = {
        scenario: {
            "status": "passed",
            "load_class": SCENARIO_LOADS[scenario][0],
            "population": SCENARIO_LOADS[scenario][1],
            "samples": SCENARIO_LOADS[scenario][1],
            "unknown_count": 0,
            "coverage_ppm": 1_000_000,
            "evidence": proof,
        }
        for scenario in SCENARIO_IDS
    }
    identities = evidence["release_identities"]
    for package in PACKAGE_IDS:
        identity = identities[package]
        for field in identity:
            if field == "evidence":
                identity[field] = proof
            elif field == "artifact_sha256":
                identity[field] = "a" * 64 if package == "aethyme" else "b" * 64
            else:
                identity[field] = "test-v1"

    for row in evidence["cohort_evidence"]:
        package, cohort = row["package"], row["cohort"]
        row["artifact_sha256"] = identities[package]["artifact_sha256"]
        day = list(COHORT_TARGETS).index(cohort) + 1
        row["observation"] = {
            "window_id": f"window-{cohort}",
            "started_at": f"2026-01-0{day}T00:00:00Z",
            "ended_at": f"2026-01-0{day}T01:00:00Z",
            "full_windows": 1,
            "actual_sessions": 30,
            "paired_samples": 30,
            "uncertainty_method": "paired_stratified_bootstrap",
            "confidence_level": 0.95,
            "task_success_lower_delta_pp": 0.0,
            "required_evidence_recall_lower_delta_pp": 0.0,
            "p95_latency_ratio_upper": 1.0,
            "p99_latency_ratio_upper": 1.0,
            "token_ratio": 1.0,
            "cost_ratio": 1.0,
            "duration_ratio": 1.0,
            "quality_gain_pp": 0.0,
            "resource_profile_id": "frozen-test-host-v1",
            "resource_profile_evidence": proof,
            "cpu_peak_ratio": 0.5,
            "memory_peak_ratio": 0.5,
            "disk_peak_ratio": 0.5,
            "io_peak_ratio": 0.5,
            "required_case_coverage_ppm": 1_000_000,
            "required_case_unknown_count": 0,
            "stop_conditions_triggered": [],
            "evidence": proof,
        }
        row["promotion"] = {
            "status": "passed",
            "target": COHORT_TARGETS[cohort],
            "evidence": proof,
        }
        row["rollback"] = {"status": "passed", "operator": "test operator", "evidence": proof}
        row["stop_conditions_review"] = {"status": "passed", "evidence": proof}

    evidence["policy_signoff"] = {
        "status": "approved",
        "reviewer": "test reviewer",
        "role": "test only",
        "signed_at": f"2026-01-0{day}T00:00:00Z",
        "matrix_sha256": matrix_digest,
        "evidence": proof,
    }
    exports = [({"scenario": key}, row) for key, row in evidence["scenario_evidence"].items()]
    exports.extend(({"package": row["package"], "cohort": row["cohort"]}, row["observation"])
                   for row in evidence["cohort_evidence"])
    for index, (subject, row) in enumerate(exports):
        path = root / f"measurement-{index}.json"
        data = measurement(matrix_digest, identities, subject, row)
        path.write_text(json.dumps(data), encoding="utf-8")
        row["evidence"] = {"path": path.name, "sha256": hashlib.sha256(path.read_bytes()).hexdigest()}
    return evidence


class R9AcceptanceTests(unittest.TestCase):
    def setUp(self) -> None:
        base = os.environ.get("AETHYME_SESSION_SCRATCH")
        if not base:
            worktree = Path(os.environ["AETHYME_WORKTREE_ROOT"])
            base = str(worktree.parent / ".aethyme-session-scratch")
        self.temp = tempfile.TemporaryDirectory(prefix="r9-acceptance-test-", dir=base)
        self.root = Path(self.temp.name)
        self.matrix, self.matrix_bytes = load_json(MATRIX_PATH)
        self.template, _ = load_json(TEMPLATE_PATH)
        self.matrix_digest = hashlib.sha256(self.matrix_bytes).hexdigest()

    def tearDown(self) -> None:
        self.temp.cleanup()

    def test_checked_in_matrix_matches_frozen_v1(self) -> None:
        self.assertEqual([], validate_matrix(self.matrix))

    def test_checked_in_template_is_not_accepted(self) -> None:
        errors = validate_evidence(self.matrix, self.template, self.root, self.matrix_digest)
        self.assertTrue(errors)
        self.assertTrue(any("unknown or not passed" in error for error in errors))
        self.assertTrue(any("rollback" in error for error in errors))

    def test_complete_digest_bound_evidence_passes_offline_checks(self) -> None:
        evidence = passing_manifest(self.matrix_digest, self.root)
        self.assertEqual([], validate_evidence(self.matrix, evidence, self.root, self.matrix_digest))

    def test_measurement_claims_are_bound_to_the_export(self) -> None:
        evidence = passing_manifest(self.matrix_digest, self.root)
        row = evidence["cohort_evidence"][0]["observation"]
        row["actual_sessions"] += 1
        evidence["scenario_evidence"]["offline_operation"]["evidence"] = evidence_reference(self.root)
        errors = validate_evidence(self.matrix, evidence, self.root, self.matrix_digest)
        self.assertEqual(2, sum("measurement export" in error for error in errors))
        row["required_case_unknown_count"] = False
        errors = validate_evidence(self.matrix, evidence, self.root, self.matrix_digest)
        self.assertTrue(any("unknowns block" in error for error in errors))

    def test_stages_cannot_share_observation_windows(self) -> None:
        evidence = passing_manifest(self.matrix_digest, self.root)
        for row in evidence["cohort_evidence"]:
            row["observation"].update(started_at="2026-01-01T00:00:00Z", ended_at="2026-01-01T01:00:00Z")
        errors = validate_evidence(self.matrix, evidence, self.root, self.matrix_digest)
        self.assertTrue(any("out-of-order" in error for error in errors))

    def test_missing_rollback_evidence_blocks_a_package_cohort(self) -> None:
        evidence = passing_manifest(self.matrix_digest, self.root)
        evidence["cohort_evidence"][0]["rollback"] = {
            "status": "passed", "operator": "test operator", "evidence": None
        }
        errors = validate_evidence(self.matrix, evidence, self.root, self.matrix_digest)
        self.assertTrue(any("rollback" in error for error in errors))

    def test_traversal_and_matrix_drift_are_rejected(self) -> None:
        evidence = passing_manifest(self.matrix_digest, self.root)
        evidence["gate_evidence"]["M0"]["evidence"] = {"path": "../outside", "sha256": "0" * 64}
        errors = validate_evidence(self.matrix, evidence, self.root, self.matrix_digest)
        self.assertTrue(any("escapes" in error for error in errors))
        changed = copy.deepcopy(self.matrix)
        changed["thresholds"]["confidence_level"] = 0.9
        self.assertTrue(any("confidence_level" in error for error in validate_matrix(changed)))

    def test_malformed_identifiers_and_null_observation_are_structured_refusals(self) -> None:
        evidence = passing_manifest(self.matrix_digest, self.root)
        evidence["cohort_evidence"][0]["package"] = ["aethyme"]
        evidence["cohort_evidence"][1]["observation"] = None
        errors = validate_evidence(self.matrix, evidence, self.root, self.matrix_digest)
        self.assertTrue(any("identifiers must be strings" in error for error in errors))
        self.assertTrue(any("observation is incomplete" in error for error in errors))

    def test_cli_reports_blocked_and_never_rolls_out_for_template(self) -> None:
        env = os.environ.copy()
        env["PYTHONDONTWRITEBYTECODE"] = "1"
        result = subprocess.run(
            [sys.executable, "-B", str(SCRIPT_DIR / "verify_r9_acceptance.py"),
             "--evidence", str(TEMPLATE_PATH), "--evidence-root", str(self.root)],
            check=False,
            capture_output=True,
            text=True,
            env=env,
        )
        self.assertEqual(2, result.returncode)
        payload = json.loads(result.stdout)
        self.assertFalse(payload["ready_for_operator_review"])
        self.assertFalse(payload["default_enabled"])
        self.assertFalse(payload["rollout_performed"])


if __name__ == "__main__":
    unittest.main()
