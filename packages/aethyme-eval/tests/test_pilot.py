"""Real offline subprocess tests of the development pilot protocol."""

import json

import pytest

from aethyme_eval.retrieval.evidence_trials import compare
from aethyme_eval.retrieval.pilot import run
from aethyme_eval.retrieval.pilot_config import digest, snapshot_digest

AGENT = """
import json, os, pathlib, sys
request = json.load(sys.stdin)
pins = request["pins"]
assert os.environ["AETHYME_PILOT_OFFLINE"] == "1"
assert not pathlib.Path("attempt").exists()
assert not (pathlib.Path(os.environ["HOME"]) / "state").exists()
(pathlib.Path(os.environ["HOME"]) / "state").write_text("private")
assert pathlib.Path("original").read_text() == "pristine"
pathlib.Path("original").write_text("changed")
pathlib.Path("attempt").write_text(pins["arm"])
json.dump({
    "pins": pins, "isolation_confirmed": True,
    "usage": {"uncached_input": 5, "cached_input": 2, "output": 3},
    "tool_nanousd": 0, "corrections": 0
}, sys.stdout)
"""

VERIFIER = """
import json, pathlib, sys
request = json.load(sys.stdin)
assert "arm" not in request["pins"]
arm = pathlib.Path("attempt").read_text()
task = request["pins"]["task_id"]
if task == "missing" and arm == "brief":
    sys.exit(1)
passed = (task == "gain" and arm == "brief") or (task == "loss" and arm != "brief")
json.dump({"pins": request["pins"], "verdict": "passed" if passed else "failed"}, sys.stdout)
"""


@pytest.fixture
def fixture(tmp_path):
    snapshot = tmp_path / "snapshot"
    snapshot.mkdir()
    (snapshot / "original").write_text("pristine")
    agent, verifier = tmp_path / "agent.py", tmp_path / "verifier.py"
    agent.write_text(AGENT)
    verifier.write_text(VERIFIER)
    scratch = tmp_path / "scratch"
    scratch.mkdir()
    tasks = [
        {
            "id": task,
            "independent_group": task,
            "seed": 1,
            "revision": "revision",
            "budget": 10,
            "verifier": digest(verifier.read_bytes()),
            "historical": False,
            "negative": False,
            "prompt": "public task",
            "nanousd_per_token": {
                "uncached_input": 1,
                "cached_input": 1,
                "output": 1,
            },
        }
        for task in ("gain", "loss", "missing")
    ]
    frozen = json.dumps(tasks).encode()
    config = {
        "offline": True,
        "adapter_mode": "trusted_offline",
        "model": "fake-model",
        "tools": "fake-tools",
        "revision": "revision",
        "freeze_sha256": digest(frozen),
        "snapshot_sha256": snapshot_digest(snapshot, 1000),
        "agent_sha256": digest(agent.read_bytes()),
        "verifier_sha256": digest(verifier.read_bytes()),
        "max_attempts": 15,
        "max_tokens": 150,
        "max_nanousd": 150,
        "max_snapshot_bytes": 1000,
        "max_output_bytes": 64000,
        "attempt_seconds": 10,
        "wall_seconds": 60,
    }
    return config, frozen, snapshot, agent, verifier, scratch


def test_gain_loss_unknown_and_real_resets(fixture):
    report = run(*fixture)
    comparison = report["brief_vs_links"]["all"]
    assert comparison["known_pairs"] == 2
    assert comparison["unknown_pairs"] == 1
    assert comparison["transitions"]["failed_to_passed"] == 1
    assert comparison["transitions"]["passed_to_failed"] == 1
    assert report["comparison"] == compare(fixture[1], report["runs"])
    assert report["accounting"]["known_tokens"] == 150
    assert report["accounting"]["known_usage"] == {
        "uncached_input": 75,
        "cached_input": 30,
        "output": 45,
    }
    assert report["accounting"]["total_usage_complete"]
    assert report["planned_order"] == report["admitted_order"]
    assert report["planned_order"][5] == ["loss", "links"]
    namespaces = [
        result["cache_namespace"]
        for arm in report["runs"].values()
        for result in arm["results"].values()
    ]
    assert len(set(namespaces)) == 15
    assert (fixture[2] / "original").read_text() == "pristine"
    assert not list(fixture[5].iterdir())


def test_caps_and_unknown_usage(fixture):
    config, frozen, snapshot, agent, verifier, scratch = fixture
    report = run(config | {"max_tokens": 10}, *fixture[1:])
    assert report["stop_reason"] == "admission_cap"
    assert report["accounting"]["not_admitted"] == 14
    assert report["comparison"]["comparisons"]["brief"]["all"]["unknown_pairs"] == 3
    agent.write_text("raise SystemExit(1)")
    report = run(
        config | {"agent_sha256": digest(agent.read_bytes())},
        frozen,
        snapshot,
        agent,
        verifier,
        scratch,
    )
    assert report["stop_reason"] == "unknown_usage"
    assert report["accounting"]["attempts_with_unknown_usage"] == 1
    assert report["accounting"]["not_admitted"] == 14
    assert not report["accounting"]["total_usage_complete"]


def test_pin_changes_rejected(fixture):
    config, frozen, snapshot, agent, verifier, scratch = fixture
    with pytest.raises(ValueError, match="identity mismatch"):
        run(config, frozen + b" ", snapshot, agent, verifier, scratch)
    (snapshot / "original").write_text("changed")
    with pytest.raises(ValueError, match="identity mismatch"):
        run(*fixture)
