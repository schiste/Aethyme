"""Refuse damaged checkpoints before any agent, report or slot write."""

import ast
import copy
import inspect
import json

import pytest
from runner_support import run_suite, write_suite

from aethyme_eval.cli import main
from aethyme_eval.runner import cli, state
from aethyme_eval.runner.slots import MARKER


@pytest.mark.parametrize("operation", [state.load, cli.run_clean])
def test_checkpoint_parsing_has_one_boundary(operation):
    calls = [
        ast.unparse(node.func)
        for node in ast.walk(ast.parse(inspect.getsource(operation)))
        if isinstance(node, ast.Call)
    ]
    assert "json.loads" not in calls
    assert "read_checkpoint" in calls or "state.read_checkpoint" in calls


def test_resume_and_cleanup_preserve_corrupt_run(tmp_path, monkeypatch, capsys):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    suite = write_suite(tmp_path)
    code, _, saved = run_suite(tmp_path, suite, "--until", "prepare")
    assert code == 0
    run = tmp_path / "run"
    slot = tmp_path / "work" / "slot-1"
    original = (slot / MARKER).read_bytes()
    sentinel = slot / "repo" / "sentinel"
    sentinel.write_text("untouched")
    path = run / "state.json"
    cases = [b'{"trials": [', b"[]", b"{}", b"\xff", b'{"a":1,"a":2}']
    for keys, invalid in (
        (("backend",), "unknown"),
        (("active_seconds",), -1),
        (("active_seconds",), float("nan")),
        (("claimed",), []),
        (("claimed",), ["./relative"]),
        (("created_dirs",), [str(tmp_path / "unrelated")]),
        (("trials", 0, "status"), "other"),
        (("trials", 0, "attempts"), []),
        (("trials", 0, "attempts", 0, "agents"), []),
        (("trials", 0, "attempts", 0, "agents", 0, "handle"), 42),
        (("trials", 0, "attempts", 0, "agents", 0, "handle"), {}),
        (("trials", 0, "outcome"), "done"),
    ):
        modified = copy.deepcopy(saved)
        parent = modified
        for key in keys[:-1]:
            parent = parent[key]
        parent[keys[-1]] = invalid
        cases.append(json.dumps(modified).encode())
    for data in cases:
        path.write_bytes(data)
        for args in (
            ["run", str(suite), "--backend", "fake", "--run-dir", str(run),
             "--work-root", str(tmp_path / "work")],
            ["run-clean", str(run)],
        ):
            assert main(args) == 2
            assert "state.json" in capsys.readouterr().err
            assert path.read_bytes() == data
            assert (slot / MARKER).read_bytes() == original
            assert sentinel.read_text() == "untouched"
            assert not (run / "report.json").exists()


def test_missing_or_symlinked_checkpoint_does_not_authorize_cleanup(tmp_path, capsys):
    run = tmp_path / "run"
    assert main(["run-clean", str(run)]) == 2
    assert "state.json" in capsys.readouterr().err
    other = tmp_path / "other"
    (run / "state.json").symlink_to(other)
    assert main(["run-clean", str(run)]) == 2
    assert (run / "state.json").is_symlink()
    assert not other.exists()
