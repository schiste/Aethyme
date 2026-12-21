import json

import pytest

from aethyme_eval.retrieval.command_window import scan
from aethyme_eval.retrieval.host_audit import reconcile


def test_window_separates_trials_without_exposing_private_content():
    cmd = "hook.UserPromptSubmit"
    known = {
        "invocation_id": "secret",
        "stage": "terminal",
        "surface": cmd,
        "ts_ms": 1,
        "outcome": "ok",
    }
    row = {
        "command": cmd,
        "ts": 1,
        "session_id": 1,
        "duration_ms": 9,
        "cpu_ms": {"user": 3},
        "knowledge_trace": "secret",
        "exit": 0,
        "knowledge_coverage": {"expected": 2, "observed": 2, "open": 0},
    }
    lines = [
        row,
        row,
        row | {"ts": 2},
        row | {"session_id": 2},
        row | {"command": "secret", "knowledge_trace": None, "exit": 4, "outcome_reason": "secret"},
        None,
    ]
    r = scan(map(json.dumps, lines), 1, 2, "1", [json.dumps(known)])
    assert r["observations"] == 3 and r["malformed_in_input"] == 1
    assert r["repeated_known_ids"] == 1 and r["host_coverage"] is None
    assert r["groups"]["known_trial/" + cmd]["counts"]["balanced_positive"] == 2
    assert r["groups"]["unclassified/other"]["counts"]["nonzero_exit"] == 1
    assert r["groups"]["unclassified/other"]["counts"]["reason_other"] == 1
    assert "secret" not in json.dumps(r)
    with pytest.raises(ValueError):
        scan([], 2, 1)


@pytest.mark.parametrize("delivery", ["silent", "context", "output_error"])
def test_failed_revision_check_cannot_be_a_success(delivery):
    host = {
        "invocation_id": "x",
        "stage": "terminal",
        "surface": "hook.UserPromptSubmit",
        "ts_ms": 1,
        "outcome": "failed",
    }
    row = {
        "command": host["surface"],
        "ts": 2,
        "knowledge_trace": "x",
        "knowledge_delivery": {"status": "verify_revision"},
        "hook_delivery": delivery,
        "exit": 0 if delivery == "output_error" else 1,
    }
    assert reconcile([json.dumps(host)], [json.dumps(row)])["totals"]["unambiguous"] == 1


def test_sessionless_requests_and_wrong_surface_cannot_hide_missing_outcomes():
    host = {
        "invocation_id": "x",
        "stage": "terminal",
        "surface": "knowledge",
        "ts_ms": 1,
        "outcome": "partial",
    }
    row = {
        "command": "knowledge.request",
        "ts": 3,
        "knowledge_trace": "x",
        "knowledge_request": {"status": "partial"},
        "exit": 0,
    }
    expected = [json.dumps(host)]

    def counts_for(item, session=None):
        return scan([json.dumps(item)], 1, 4, session, expected)["known_reconciliation"]["totals"]

    assert counts_for(row)["unambiguous"] == 1
    assert counts_for(row, "1")["missing"] == 1
    wrong = counts_for(row | {"command": "hook.UserPromptSubmit"})
    assert wrong["missing"] == wrong["unexpected"] == 1
    assert counts_for(row | {"exit": 1})["outcome_mismatch"] == 1
    assert scan([], 1, 4)["known_reconciliation"] is None
