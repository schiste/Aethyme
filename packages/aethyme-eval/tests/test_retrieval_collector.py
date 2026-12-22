import hashlib
import json
from pathlib import Path

import pytest

from scripts.collect_retrieval import collect, validate_pair


def manifest():
    return {
        "schema_version": 1,
        "git_head": "a" * 40,
        "revision": "b" * 64,
        "tasks": [{"id": "one", "question": "Where is the config?"}],
    }


def setup_mocks(monkeypatch, response):
    class Proc:
        def __init__(self, stdout):
            self.stdout = stdout

    def run(argv, **kwargs):
        if argv[:2] == ["git", "rev-parse"]:
            return Proc("a" * 40 + "\n")
        payload = json.loads(kwargs["input"])
        if payload["operation"] == "capabilities":
            result = {"status": "ok", "revision": "b" * 64, "result": {}}
        else:
            result = {"status": "partial", "revision": "b" * 64, "result": {"citations": response}}
        return Proc(json.dumps(result))

    monkeypatch.setattr("scripts.collect_retrieval.subprocess.run", run)


def test_collect_is_blinded_and_pins_manifest_and_head(monkeypatch, tmp_path):
    setup_mocks(
        monkeypatch,
        [
            {"id": "c1", "path": "src/config.rs", "start_line": 2, "end_line": 5},
            {"id": "c2", "path": "src/config.rs", "start_line": 7, "end_line": 8},
        ],
    )
    tasks = manifest()
    binary = tmp_path / "aethyme"
    binary.write_bytes(b"mock executable")
    result = collect(tasks, binary, tmp_path)
    expected = hashlib.sha256(
        json.dumps(tasks, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()
    ).hexdigest()
    assert result["git_head"] == tasks["git_head"]
    assert result["manifest_sha256"] == expected
    assert result["results"]["one"]["ranked"] == ["src/config.rs"]
    assert len(result["results"]["one"]["citations"]) == 2
    assert result["binary_sha256"] == hashlib.sha256(b"mock executable").hexdigest()
    assert result["results"]["one"]["status"] == "partial"
    assert "candidates" not in result["results"]["one"]


def test_collector_rejects_embedded_labels(monkeypatch, tmp_path):
    setup_mocks(monkeypatch, [])
    tasks = manifest()
    tasks["tasks"][0]["grades"] = {"src/config.rs": 3}
    with pytest.raises(ValueError, match="only id and question"):
        collect(tasks, tmp_path / "aethyme", tmp_path)


def test_collector_rejects_unknown_manifest_keys_and_empty_pins():
    tasks = manifest()
    with pytest.raises(ValueError, match="exactly"):
        collect(dict(tasks, extra="bad"), Path("missing"), Path("missing"))
    tasks = manifest()
    tasks["revision"] = "  "
    with pytest.raises(ValueError, match="non-empty"):
        collect(tasks, Path("missing"), Path("missing"))


def test_collector_rejects_head_mismatch(monkeypatch, tmp_path):
    setup_mocks(monkeypatch, [])
    tasks = manifest()
    tasks["git_head"] = "c" * 40
    with pytest.raises(ValueError, match="Git HEAD"):
        collect(tasks, tmp_path / "aethyme", tmp_path)


def test_pair_requires_same_manifest_head_and_task_ids():
    arm = {
        "schema_version": 1,
        "split": "heldout",
        "git_head": "a" * 40,
        "revision": "b" * 64,
        "manifest_sha256": "c" * 64,
        "binary_sha256": "d" * 64,
        "results": {"one": {}},
    }
    validate_pair(arm, dict(arm, binary_sha256="e" * 64))
    candidate = dict(arm, git_head="d" * 40)
    with pytest.raises(ValueError, match="share manifest"):
        validate_pair(arm, candidate)
