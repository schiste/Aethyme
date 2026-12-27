"""Require complete internal seats between plan ingestion and record writing."""

import ast
import inspect
from types import SimpleNamespace

import pytest

from aethyme_eval.runner.spec import agent_record, seats


def test_record_uses_required_seat_fields():
    tree = ast.parse(inspect.getsource(agent_record))
    assert not [
        node.attr for node in ast.walk(tree)
        if isinstance(node, ast.Attribute) and isinstance(node.value, ast.Name)
        and node.value.id == "seat" and node.attr in {"get", "setdefault"}
    ]


@pytest.mark.parametrize("options", [None, {}, {"moves": False}, {"moves": True}])
def test_normalized_launch_seat(tmp_path, options):
    task = SimpleNamespace(prompt="run", slots={"a1": "local"})
    plan = None
    if options is not None:
        slot = {"slot": "a1", "directory": str(tmp_path), "prompt": "run", **options}
        plan = {"repo": str(tmp_path), "slots": [slot]}
    seat, = seats(task, "local", plan, tmp_path, tmp_path, "repo")
    assert seat["moves"] is bool(options and options["moves"])
    assert (seat["args"], seat["env"], seat["path"]) == ([], {}, [])
