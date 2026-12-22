import json
import unittest

from test_review_gate import fixture

from aethyme_eval.retrieval.review_gate_packet import worksheet
from aethyme_eval.retrieval.review_gate_schema import digest


class TestReviewPacket(unittest.TestCase):
    def test_blind_packet_is_pinned_and_ungraded(self):
        registration, manifest, _, source = fixture()
        questions = [
            {"id": case["id"], "question": f"Synthetic prompt {case['id']}"}
            for case in manifest["cases"]
        ]
        manifest_bytes = json.dumps(manifest).encode()
        questions_bytes = json.dumps(questions).encode()
        registration["manifest_sha256"] = digest(manifest_bytes)
        registration["questions_sha256"] = digest(questions_bytes)
        registration_bytes = json.dumps(registration).encode()
        packet = worksheet(registration_bytes, manifest_bytes, questions_bytes, source)
        self.assertEqual(len(packet["tasks"]), 36)
        self.assertTrue(all(row["judgment"] is None for row in packet["tasks"]))
        self.assertFalse(packet["release_authorized"])
        with self.assertRaises(ValueError):
            worksheet(registration_bytes, manifest_bytes, b"[]", source)
