"""The treatment of missing evidence agrees across runner consumers."""

import ast
import inspect

import pytest

from aethyme_eval.runner import limits, model, rows


def test_consumers_do_not_redeclare_outcome_groups():
    for module in (limits, rows):
        for node in ast.walk(ast.parse(inspect.getsource(module))):
            if isinstance(node, (ast.List, ast.Set, ast.Tuple)):
                names = {x.value for x in node.elts if isinstance(x, ast.Constant)}
                assert len(names.intersection(model.OUTCOMES)) < 2


@pytest.mark.parametrize("outcome", [*model.OUTCOMES, "done", None, "legacy"])
def test_evidence_policy(outcome):
    unmeasured = {"launch_failed", "infrastructure_error", "blocked_trust"}
    assert (outcome in model.ABORTING) == (outcome in unmeasured)
    assert (outcome in model.RETRYABLE) == (outcome in {"launch_failed", "infrastructure_error"})
    agent = {"outcome": outcome, "usage": {"total": None}}
    trial = dict(id="1", arm="a", task="t", provider="p", repetition=1, outcome=outcome,
                 attempts=[{"agents": [agent]}])
    expected = None if outcome in unmeasured or outcome is None else outcome == "completed"
    assert rows.row(trial)["success"] is expected
    needs_usage = outcome in {
        "done", "completed", "failed_task", "timed_out", "rate_limited", "blocked_approval"
    }
    assert limits.tokens_used({"trials": [trial]}) == (0, needs_usage)
    agent["usage"]["total"] = 9
    assert limits.tokens_used({"trials": [trial]}) == (9, False)
