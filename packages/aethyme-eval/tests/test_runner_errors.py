"""Cleanup failures must retain their cause and never authorize deletion."""

import ast
import inspect
from types import SimpleNamespace

import pytest

from aethyme_eval.runner import slots
from aethyme_eval.runner.clean import clean
from aethyme_eval.runner.model import SuiteError


def test_no_silent_io_handlers():
    for module in (slots,):
        for handler in ast.walk(ast.parse(inspect.getsource(module))):
            if isinstance(handler, ast.ExceptHandler) and handler.type:
                names = {node.id for node in ast.walk(handler.type) if isinstance(node, ast.Name)}
                if names & {"PermissionError", "OSError"}:
                    assert any(isinstance(node, ast.Raise) for node in ast.walk(handler))


def test_unreadable_marker(tmp_path):
    (tmp_path / slots.MARKER).mkdir()
    with pytest.raises(SuiteError, match="cannot read") as caught:
        slots.reset(tmp_path)
    assert isinstance(caught.value.__cause__, IsADirectoryError)
    run = SimpleNamespace(state={"trials": [], "claimed": [str(tmp_path)], "run_id": "mine"})
    assert "cannot read" in clean(run)[0]


def test_missing_run_id_does_not_authorize_cleanup(tmp_path):
    (tmp_path / slots.MARKER).write_text('{"owner":"work-slot-runner"}')
    run = SimpleNamespace(state={"trials": [], "claimed": [str(tmp_path)], "run_id": "mine"})
    assert "no longer" in clean(run)[0]


def test_null_state_id_cannot_bypass_ownership(tmp_path):
    precious = tmp_path / "result"
    precious.write_text("keep")
    (tmp_path / slots.MARKER).write_text('{"owner":"work-slot-runner","run_id":"other"}')
    run = SimpleNamespace(state={"trials": [], "claimed": [str(tmp_path)], "run_id": None})
    assert "run ID" in clean(run)[0]
    assert precious.read_text() == "keep"
