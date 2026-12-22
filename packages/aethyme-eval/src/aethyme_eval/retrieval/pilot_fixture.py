"""Generate an auditable six-task, thirty-attempt synthetic pilot."""

import argparse
import json
from pathlib import Path

AGENT = b"""import json, os, pathlib, sys
request = json.load(sys.stdin)
pins = request["pins"]
assert os.environ["AETHYME_PILOT_OFFLINE"] == "1"
workspace = pathlib.Path.cwd()
home = pathlib.Path(os.environ["HOME"])
assert (workspace / "initial.txt").read_text() == "pristine"
assert not (workspace / "outcome.json").exists()
assert not (home / "cache" / "attempt").exists()
assert not (home / "history" / "attempt").exists()
(workspace / "initial.txt").write_text("modified")
(home / "cache" / "attempt").write_text(pins["cache_namespace"])
(home / "history" / "attempt").write_text("synthetic")
(workspace / "outcome.json").write_text(json.dumps({
    "task": pins["task_id"], "arm": pins["arm"]
}))
json.dump({
    "pins": pins, "isolation_confirmed": True,
    "usage": {"uncached_input": 5, "cached_input": 2, "output": 3},
    "tool_nanousd": 0, "corrections": 0,
}, sys.stdout)
"""

VERIFIER = b"""import json, pathlib, sys
request = json.load(sys.stdin)
pins = request["pins"]
assert "arm" not in pins
work = json.loads(pathlib.Path("outcome.json").read_text())
assert work["task"] == pins["task_id"]
arm = work["arm"]
task = work["task"]
passed = {
    "gain": {"brief", "graph", "history"},
    "loss": {"off", "links", "graph", "history"},
    "missing": {"off", "links", "graph", "history"},
    "neutral": {"off", "links", "brief", "graph", "history"},
    "historical": {"history"},
    "negative": {"off", "links", "brief"},
}
if task == "missing" and arm == "brief":
    sys.exit(1)
json.dump({
    "pins": pins, "verdict": "passed" if arm in passed[task] else "failed",
    "required_evidence_recall": None if task == "negative" else int(arm in passed[task])
}, sys.stdout)
"""


def generate(directory):
    """Write all fixture inputs to a new directory, without running adapters."""
    # Import locally so pilot_config can also enforce exact fixture script identity.
    from .pilot_config import digest, snapshot_digest

    directory = Path(directory)
    directory.mkdir()
    snapshot = directory / "snapshot"
    snapshot.mkdir()
    (snapshot / "initial.txt").write_text("pristine")
    (directory / "scratch").mkdir()
    (directory / "agent.py").write_bytes(AGENT)
    (directory / "verifier.py").write_bytes(VERIFIER)
    tasks = [
        {
            "id": name,
            "independent_group": name,
            "seed": 1,
            "revision": "synthetic-v1",
            "budget": 10,
            "verifier": digest(VERIFIER),
            "historical": name == "historical",
            "negative": name == "negative",
            "prompt": "Synthetic development task " + name,
            "nanousd_per_token": {"uncached_input": 0, "cached_input": 0, "output": 0},
        }
        for name in ("gain", "loss", "missing", "neutral", "historical", "negative")
    ]
    frozen = json.dumps(tasks, sort_keys=True).encode()
    (directory / "tasks.json").write_bytes(frozen)
    config = {
        "offline": True,
        "adapter_mode": "synthetic",
        "model": "synthetic-model",
        "tools": "synthetic-tools",
        "revision": "synthetic-v1",
        "freeze_sha256": digest(frozen),
        "snapshot_sha256": snapshot_digest(snapshot, 1000),
        "agent_sha256": digest(AGENT),
        "verifier_sha256": digest(VERIFIER),
        "max_attempts": 30,
        "max_tokens": 300,
        "max_nanousd": 0,
        "max_snapshot_bytes": 1000,
        "max_output_bytes": 64000,
        "attempt_seconds": 10,
        "wall_seconds": 60,
    }
    (directory / "config.json").write_text(json.dumps(config, sort_keys=True))
    return (
        config,
        frozen,
        snapshot,
        directory / "agent.py",
        directory / "verifier.py",
        directory / "scratch",
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    generate(args.directory)


if __name__ == "__main__":
    main()
