"""Illegal transitions must fail before slot, process or scoring work."""

import ast
import inspect

import pytest

from aethyme_eval.runner import attempt, finish
from aethyme_eval.runner.model import SuiteError


@pytest.mark.parametrize("operation", [attempt.prepare, attempt.launch, finish.finish])
def test_transition_guard_precedes_work(operation):
    body = ast.parse(inspect.getsource(operation)).body[0].body
    first = body[1] if inspect.getdoc(operation) else body[0]
    assert "transition(" in ast.unparse(first)


@pytest.mark.parametrize("status", ["pending", "prepared", "running", "done"])
def test_reject_out_of_order_calls(status):
    current = {"outcome": None, "launched": status == "running", "agents": [{"outcome": None}]}
    trial = {"status": status, "attempts": [current]}
    if status != "pending":
        with pytest.raises(SuiteError, match="prepare"):
            attempt.prepare(None, trial, None)
    with pytest.raises(SuiteError, match="launch"):
        attempt.launch(None, trial, current.copy())
    with pytest.raises(SuiteError, match="finish"):
        finish.finish(None, trial)
    assert trial["status"] == status


@pytest.mark.parametrize("key, value", [("launched", True), ("outcome", "infrastructure_error")])
def test_reject_replayed_or_failed_launch(key, value):
    current = {"launched": False, "outcome": None, key: value}
    with pytest.raises(SuiteError, match="launch"):
        attempt.launch(None, {"status": "prepared", "attempts": [current]}, current)


@pytest.mark.parametrize("status", ["prepared", "running"])
def test_finish_destinations(status):
    from aethyme_eval.runner.transitions import transition

    current = {
        "launched": status == "running",
        "outcome": "infrastructure_error" if status == "prepared" else None,
        "agents": [] if status == "prepared" else [{"outcome": "done"}],
    }
    trial = {"status": status, "attempts": [current]}
    assert transition(trial, "finish") == {"retry": "pending", "final": "done"}


def test_no_parallel_lifecycle_flags():
    flags = {"pending", "prepared", "running", "launched", "done", "failed", "finished", "closed"}

    def check(source):
        for scope in ast.walk(ast.parse(source)):
            if not isinstance(scope, (ast.FunctionDef, ast.ClassDef)):
                continue
            names = set()
            for node in ast.walk(scope):
                if isinstance(node, ast.Assign) and isinstance(node.value, ast.Constant):
                    if type(node.value.value) is bool:
                        names.update(t.id for t in node.targets if isinstance(t, ast.Name))
                if isinstance(node, ast.Dict):
                    names.update(
                        k.value for k, v in zip(node.keys, node.values, strict=True)
                        if isinstance(k, ast.Constant) and isinstance(k.value, str)
                        and isinstance(v, ast.Constant) and type(v.value) is bool
                    )
            if len({name.removeprefix("is_") for name in names} & flags) >= 3:
                yield scope.name

    assert list(check("def f(): is_pending = running = failed = False")) == ["f"]
    for module in (attempt, finish):
        assert not list(check(inspect.getsource(module)))
