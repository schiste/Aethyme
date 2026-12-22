import json

import pytest

from aethyme_eval.retrieval.host_audit import reconcile


def test_independent_host_coverage_and_privacy():
    rows = [
        {
            "invocation_id": f"private-{i}",
            "surface": "hook.UserPromptSubmit",
            "stage": "terminal",
            "ts_ms": 100,
            "outcome": outcome,
        }
        for i, outcome in enumerate(("ok", "silent", "stale", "refused", "failed", "cancelled"))
    ]
    baseline = reconcile(map(json.dumps, rows), map(json.dumps, rows))
    assert baseline["totals"]["coverage"] == 1
    observed = [rows[0], rows[1], rows[1], rows[2] | {"ts_ms": 1200}, rows[4], rows[5]]
    report = reconcile(map(json.dumps, rows), map(json.dumps, observed))
    assert report["totals"]["coverage"] == 4 / 6
    assert report["totals"]["duplicate"] == report["totals"]["late"] == 1
    assert report["totals"]["missing"] == 1
    assert report["totals"]["unambiguous_coverage"] == 3 / 6
    assert "private-" not in json.dumps(report)
    with pytest.raises(ValueError, match="duplicate"):
        reconcile(map(json.dumps, rows + rows), [])


def test_legacy_terminal_and_timing():
    host = {
        "invocation_id": "unique",
        "surface": "hook.UserPromptSubmit",
        "stage": "terminal",
        "ts_ms": 10,
        "outcome": "silent",
    }
    dispatch = host | {"stage": "dispatch", "ts_ms": 2, "outcome": "ok"}
    observed = {
        "command": host["surface"],
        "knowledge_trace": "unique",
        "ts": 12,
        "hook_delivery": "silent",
        "knowledge_delivery": {"status": "verify_revision"},
        "private": "secret",
    }
    report = reconcile(map(json.dumps, (host, dispatch)), map(json.dumps, (observed, dispatch)))
    assert report["totals"]["coverage"] == 1
    assert report["stage_timings_ms"]["dispatch-terminal"]["mean"] == 10
    assert "secret" not in json.dumps(report)


def test_invalid_request_is_a_measured_terminal():
    expected = {
        "invocation_id": "trial",
        "surface": "knowledge",
        "stage": "terminal",
        "ts_ms": 101,
        "outcome": "invalid",
    }
    event = {
        "command": "knowledge.request",
        "knowledge_trace": "trial",
        "ts": 102,
        "exit": 1,
        "knowledge_request": {"status": "invalid"},
    }
    r = reconcile([json.dumps(expected)], [json.dumps(event)])
    assert r["totals"]["unambiguous"] == 1
    assert r["totals"]["malformed_observed"] == 0
