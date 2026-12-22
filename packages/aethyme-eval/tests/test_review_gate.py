import json
import unittest

from aethyme_eval.retrieval.review_gate import check
from aethyme_eval.retrieval.review_gate_schema import digest


def fixture():
    revision = "a" * 40
    source = b"synthetic pinned source manifest"
    cases = [
        {
            "id": f"case-{i:02}",
            "group": f"group-{i:02}",
            "author": "author",
            "split": "heldout",
            "category": "discovery",
            "slices": ["navigation"],
            "reserve": i >= 30,
            "eligible": True,
            "exclusion_reason": "",
        }
        for i in range(36)
    ]
    manifest = {
        "source_manifest_sha256": digest(source),
        "playground": "Playground/synthetic",
        "revision": revision,
        "cases": cases,
    }
    judgment = {
        "revision": revision,
        "answerability": "positive",
        "grades": {"span": 3},
        "sufficient_sets": [["span"]],
        "forbidden": [],
        "stale": [],
        "expected_outcome": "synthetic verified outcome",
    }
    labels = [
        {
            "id": case["id"],
            "reviews": [
                {"reviewer": name, "blinded": True, "judgment": dict(judgment)}
                for name in ("reviewer-1", "reviewer-2")
            ],
        }
        for case in cases
    ]
    registration = {
        "source_manifest_sha256": digest(source),
        "revision": revision,
        "playground": "Playground/synthetic",
        "permitted_snapshot": True,
        "permission_reference": "synthetic-test-record",
        "selection_rule": "first_matching_reserve_by_id",
        "categories": ["discovery"],
        "required_slices": [{"split": "heldout", "slice": "discovery", "denominator": "positive"}],
    }
    return registration, manifest, labels, source


def evaluate(registration, manifest, labels, source):
    manifest_bytes = json.dumps(manifest).encode()
    registration["manifest_sha256"] = digest(manifest_bytes)
    registration_bytes = json.dumps(registration).encode()
    labels_bytes = json.dumps(labels).encode()
    freeze_bytes = json.dumps(
        {
            "registration_sha256": digest(registration_bytes),
            "manifest_sha256": digest(manifest_bytes),
            "labels_sha256": digest(labels_bytes),
            "operator": "synthetic-operator",
            "external_attestation_reference": "synthetic-test-only-reference",
            "decision": "signed_off",
        }
    ).encode()
    return check(registration_bytes, manifest_bytes, labels_bytes, freeze_bytes, source)


class TestReviewGate(unittest.TestCase):
    def test_grouped_reserve_and_unknown(self):
        registration, manifest, labels, source = fixture()
        result = evaluate(registration, manifest, labels, source)
        self.assertTrue(result["eligible_for_independent_comparison"])
        self.assertFalse(result["release_authorized"])

        manifest["cases"][0].update(eligible=False, exclusion_reason="out of scope")
        result = evaluate(registration, manifest, labels, source)
        self.assertEqual(result["selected_independent_groups"], 30)
        labels[30]["reviews"][1]["judgment"] = None
        result = evaluate(registration, manifest, labels, source)
        self.assertEqual(result["unknown_selected_groups"], 1)
        self.assertFalse(result["eligible_for_independent_comparison"])
        labels[30]["adjudication"] = {
            "reviewer": "reviewer-3",
            "blinded": True,
            "judgment": labels[30]["reviews"][0]["judgment"],
        }
        self.assertTrue(
            evaluate(registration, manifest, labels, source)["eligible_for_independent_comparison"]
        )

    def test_duplicate_and_provenance(self):
        registration, manifest, labels, source = fixture()
        with self.assertRaises(ValueError):
            evaluate(registration, manifest, labels + [labels[0]], source)
        with self.assertRaises(ValueError):
            evaluate(registration, manifest, labels, b"wrong source")
        manifest["cases"][1]["group"] = manifest["cases"][0]["group"]
        manifest["cases"][1]["split"] = "operator"
        with self.assertRaises(ValueError):
            evaluate(registration, manifest, labels, source)
        manifest["cases"][1]["split"] = "heldout"
        result = evaluate(registration, manifest, labels, source)
        self.assertEqual(result["selected_independent_groups"], 29)
        self.assertFalse(result["eligible_for_independent_comparison"])
