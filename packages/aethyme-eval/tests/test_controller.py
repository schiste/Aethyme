"""Synthetic ledger evidence only: exercises the UI adapter, never candidate code."""

import json
import os
import tempfile
import unittest
from pathlib import Path

from test_improve import fixture

from aethyme_eval.improve.controller import act


class ControllerTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name)
        self.root = self.base / "knowledge"
        self.playground = self.base / "Playground" / "unit"
        self.candidate = self.playground / "candidate"
        self.root.mkdir()
        self.candidate.mkdir(parents=True)
        bundle = fixture()
        names = {
            "plan": "plan.json",
            "baseline": "baseline.json",
            "run": "run.json",
            "verify": "verify.json",
        }
        for key, name in names.items():
            (self.base / name).write_text(json.dumps(bundle[key]))
        self.evidence_paths = {key: self.base / name for key, name in names.items()}
        config = {
            "schema": "chau7.experiment/1",
            "knowledge_root": str(self.root),
            "playground_root": str(self.playground),
            "candidate_path": str(self.candidate),
            "ledger": str(self.base / "ledger.db"),
            "evidence": {key: str(path) for key, path in self.evidence_paths.items()},
        }
        config_path = self.base / "config.json"
        config_path.write_text(json.dumps(config))
        self.old_cwd = Path.cwd()
        self.old_env = os.environ.get("CHAU7_EXPERIMENT_CONFIG")
        os.chdir(self.root)
        os.environ["CHAU7_EXPERIMENT_CONFIG"] = str(config_path)
        self.addCleanup(self._restore)

    def _restore(self):
        os.chdir(self.old_cwd)
        if self.old_env is None:
            os.environ.pop("CHAU7_EXPERIMENT_CONFIG", None)
        else:
            os.environ["CHAU7_EXPERIMENT_CONFIG"] = self.old_env

    def test_complete_run_and_stage_bound_revision(self):
        state = act("inspect")
        self.assertEqual(state["status"], "ready")
        self.assertNotEqual(state["revision"], "0")
        state = act("plan", state["revision"])
        stale = state["revision"]
        state = act("pause", stale)
        self.assertEqual(state["status"], "paused")
        state = act("resume", state["revision"])
        self.assertNotEqual(state["revision"], stale)
        state = act("baseline", state["revision"])
        self.assertNotEqual(state["revision"], stale)
        with self.assertRaises(ValueError):
            act("start", stale)
        state = act("start", state["revision"])
        state = act("compare", state["revision"])
        state = act("verify", state["revision"])
        self.assertEqual(
            (state["status"], state["gain"], state["cost"], state["duration_ms"]),
            ("verified", 0.1, 6, 30),
        )

    def test_evidence_change_invalidates_actions_but_not_safe_stop(self):
        state = act("inspect")
        state = act("plan", state["revision"])
        planned_revision = state["revision"]
        data = json.loads(self.evidence_paths["baseline"].read_text())
        data["baseline"] = 0.4
        self.evidence_paths["baseline"].write_text(json.dumps(data))
        fresh = act("inspect")
        self.assertNotEqual(fresh["revision"], planned_revision)
        with self.assertRaises(ValueError):
            act("baseline", fresh["revision"])
        self.assertEqual(act("stop", planned_revision)["status"], "reverted")

    def test_stop_is_terminal(self):
        state = act("plan", act("inspect")["revision"])
        state = act("baseline", state["revision"])
        state = act("start", state["revision"])
        state = act("stop", state["revision"])
        self.assertEqual(state["status"], "reverted")
        with self.assertRaises(ValueError):
            act("compare", state["revision"])
        with self.assertRaises(ValueError):
            act("stop", state["revision"])


if __name__ == "__main__":
    unittest.main()
