from __future__ import annotations

import copy
import unittest

from aethyme_eval.qualification import freeze_baseline, qualify_candidate


class QualificationTests(unittest.TestCase):
    def setUp(self) -> None:
        self.baseline = {
            "schema_version": "aethyme-eval-run-v1",
            "run_id": "baseline-test-only",
            "revision": "a" * 40,
            "binary_version": "test-binary-1",
            "source_result_schema": "test-source-v1",
            "host_cache": "isolated-test",
            "repo_heads": {"playground-a": "a" * 40},
            "fixture_set_sha256": "c" * 64,
            "label_manifest_sha256": "d" * 64,
            "samples": [
                {"id": "q1", "quality": 0.60, "cost": 1.0, "latency_ms": 100.0},
                {"id": "q2", "quality": 0.70, "cost": 1.0, "latency_ms": 100.0},
                {"id": "q3", "quality": 0.80, "cost": 1.0, "latency_ms": 100.0},
            ],
        }
        self.candidate = {
            **self.baseline,
            "run_id": "candidate-test-only",
            "revision": "e" * 40,
            "binary_version": "test-binary-2",
            "samples": [
                {"id": "q1", "quality": 0.70, "cost": 0.9, "latency_ms": 95.0},
                {"id": "q2", "quality": 0.80, "cost": 0.9, "latency_ms": 95.0},
                {"id": "q3", "quality": 0.90, "cost": 0.9, "latency_ms": 95.0},
            ],
        }
        self.policy = {
            "policy_id": "m1-test-policy-v1",
            "minimum_samples": 3,
            "minimum_quality_gain": 0.05,
            "max_quality_regression": 0.02,
            "max_cost_ratio": 1.25,
            "max_latency_ratio": 1.50,
            "bootstrap_seed": 2450,
            "bootstrap_replicates": 1000,
        }
        self.labels = {
            "status": "independent-human-reviewed",
            "independent": True,
            "blinded": True,
            "agent_generated": False,
            "reviewers": ["synthetic-reviewer-a", "synthetic-reviewer-b"],
            "manifest_sha256": "d" * 64,
            "attestation_sha256": "e" * 64,
        }
        self.lock = freeze_baseline(self.baseline, self.policy)

    def test_baseline_freezes_and_candidate_gain_is_reported(self) -> None:
        report = qualify_candidate(self.lock, self.baseline, self.candidate, self.policy, self.labels)
        self.assertEqual(self.lock["sample_count"], 3)
        self.assertEqual(report["classification"], "gain")
        self.assertTrue(report["accepted"])
        self.assertAlmostEqual(report["metrics"]["quality"]["mean"], 0.1)
        self.assertAlmostEqual(report["metrics"]["quality"]["ci95"][0], 0.1)
        self.assertAlmostEqual(report["metrics"]["quality"]["ci95"][1], 0.1)
        self.assertEqual(report["metrics"]["quality"]["paired_wins"], 3)

    def test_quality_regression_is_rejected_even_when_resources_improve(self) -> None:
        candidate = copy.deepcopy(self.candidate)
        for sample in candidate["samples"]:
            sample["quality"] = 0.50
            sample["cost"] = 0.50
            sample["latency_ms"] = 50.0
        report = qualify_candidate(self.lock, self.baseline, candidate, self.policy, self.labels)
        self.assertEqual(report["classification"], "rejected-regression")
        self.assertFalse(report["accepted"])
        self.assertIn("quality fell", report["reasons"][0])

    def test_unproven_incomplete_and_mutated_evidence_stays_inconclusive(self) -> None:
        bad_policy = {**self.policy, "minimum_quality_gain": -0.01}
        with self.assertRaises(ValueError):
            freeze_baseline(self.baseline, bad_policy)

        labels = {**self.labels, "agent_generated": True}
        report = qualify_candidate(self.lock, self.baseline, self.candidate, self.policy, labels)
        self.assertEqual(report["classification"], "inconclusive")
        self.assertFalse(report["accepted"])
        self.assertIn("human label provenance", report["reasons"][0])
        self.assertIn("metrics", report)

        whitespace_labels = {**self.labels, "reviewers": [" reviewer-a ", "reviewer-a"]}
        report = qualify_candidate(self.lock, self.baseline, self.candidate, self.policy, whitespace_labels)
        self.assertEqual(report["classification"], "inconclusive")

        candidate = copy.deepcopy(self.candidate)
        candidate["samples"].pop()
        report = qualify_candidate(self.lock, self.baseline, candidate, self.policy, self.labels)
        self.assertEqual(report["classification"], "inconclusive")
        self.assertIn("exactly the frozen baseline sample ids", report["reasons"][0])

        baseline = copy.deepcopy(self.baseline)
        baseline["samples"][0]["quality"] += 0.01
        report = qualify_candidate(self.lock, baseline, self.candidate, self.policy, self.labels)
        self.assertEqual(report["classification"], "inconclusive")
        self.assertIn("changed after freeze", report["reasons"][0])

        policy = {**self.policy, "minimum_quality_gain": 0.001}
        report = qualify_candidate(self.lock, self.baseline, self.candidate, policy, self.labels)
        self.assertEqual(report["classification"], "inconclusive")
        self.assertIn("changed after freeze", report["reasons"][0])

        zero_cost = copy.deepcopy(self.baseline)
        for sample in zero_cost["samples"]:
            sample["cost"] = 0.0
        zero_candidate = copy.deepcopy(self.candidate)
        for sample in zero_candidate["samples"]:
            sample["cost"] = 0.0
        zero_lock = freeze_baseline(zero_cost, self.policy)
        report = qualify_candidate(zero_lock, zero_cost, zero_candidate, self.policy, self.labels)
        self.assertEqual(report["classification"], "inconclusive")
        self.assertIn("zero baseline cost", report["reasons"][0])

        zero_latency = copy.deepcopy(self.baseline)
        for sample in zero_latency["samples"]:
            sample["latency_ms"] = 0.0
        zero_latency_candidate = copy.deepcopy(self.candidate)
        zero_latency_lock = freeze_baseline(zero_latency, self.policy)
        report = qualify_candidate(zero_latency_lock, zero_latency, zero_latency_candidate, self.policy, self.labels)
        self.assertEqual(report["classification"], "inconclusive")
        self.assertIn("zero baseline cost or latency", report["reasons"][0])
