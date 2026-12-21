import json
import unittest

from aethyme_eval.retrieval.audit_sample import assess, audit_plan, selection


def fixture():
    rows = [
        {
            "id": f"g{i}",
            "split": "development",
            "workflow": f"workflow-{i % 2}",
            "slices": ["synthetic"],
            "previous_failure": i < 2,
            "targeted_dispute": i == 0,
        }
        for i in range(6)
    ]
    return json.dumps(rows).encode(), rows


class TestAuditSample(unittest.TestCase):
    def test_representative_and_random_calibration(self):
        frozen, rows = fixture()
        chosen = selection(frozen, 2, 12)
        self.assertEqual(set(chosen["selected"]), {"g0", "g1"})
        self.assertEqual(
            chosen,
            selection(json.dumps(list(reversed(rows))).encode(), 2, 12)
            | {"inventory_sha256": chosen["inventory_sha256"]},
        )
        results = [
            {
                "id": row["id"],
                "regression": row["id"] == "g4",
                "critical": row["id"] == "g4",
                "shortcut_regression": False if row["id"] in chosen["selected"] else None,
                "judge_success": True,
                "human_success": None,
            }
            for row in rows
        ]
        plan = audit_plan(frozen, json.dumps(results).encode(), 2, 43)
        self.assertEqual(len(plan["random_audit"]), 4)
        for row in results:
            if row["id"] in plan["random_audit"]:
                row["human_success"] = False
        report = assess(
            frozen,
            json.dumps(chosen).encode(),
            json.dumps(plan).encode(),
            json.dumps(results).encode(),
        )
        self.assertTrue(report["shortcut_disabled"])
        self.assertEqual(report["slices"]["all"]["shortcut_misses"], 1)
        self.assertEqual(
            report["slices"]["all"]["random_audit"]["predicted_success"]["error_rate"], 1
        )
        self.assertFalse(report["release_authorized"])

    def test_rejects_non_development_and_missing_full_suite(self):
        frozen, rows = fixture()
        rows[0]["split"] = "heldout"
        with self.assertRaises(ValueError):
            selection(json.dumps(rows).encode(), 2, 12)
        with self.assertRaises(ValueError):
            audit_plan(frozen, b"[]", 1, 12)
