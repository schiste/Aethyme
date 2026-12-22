import json

from aethyme_eval.retrieval.telemetry_trials import summarize

TRACE = "140b426f-2534-446c-9702-f657ba108b11"
SENT = {
    "command": "hook.UserPromptSubmit",
    "ts": 100,
    "knowledge_trace": TRACE,
    "hook_delivery": "context",
    "output_bytes": 3,
    "knowledge_delivery": {"mode": "replace", "status": "verify_revision", "included": 1},
}
OPEN = {
    "command": "knowledge.request",
    "exit": 0,
    "ts": 125,
    "knowledge_trace": TRACE,
    "knowledge_request": {"operation": "read", "status": "partial", "citations": 1},
}
END = {"command": "submit", "ts": 128, "exit": 0, "outcome": "succeeded", "knowledge_trace": TRACE}


def test_one_read_per_delivery_and_redaction():
    data = summarize(map(json.dumps, [SENT, OPEN | {"private": "secret"}, OPEN, END]))
    counts = data["counts"]
    assert data["mean_ms_to_observed_read"] == 25
    assert (
        counts["windows_with_read"]
        == counts["submit_after_read"]
        == counts["submit_succeeded"]
        == 1
    )
    assert TRACE not in json.dumps(data) and "secret" not in json.dumps(data)


def test_refuse_cross_trace_failed_equal_time_and_expired_associations():
    other = TRACE[:-1] + "2"
    rows = [
        SENT | {"hook_delivery": "output_error"},
        OPEN,
        SENT,
        OPEN | {"knowledge_trace": other},
        OPEN | {"exit": 1},
        OPEN | {"ts": 100},
        OPEN | {"ts": 3600101},
        END,
    ]
    data = summarize(map(json.dumps, rows))
    assert data["mean_ms_to_observed_read"] is None
    assert data["counts"]["expired_windows"] == data["counts"]["ambiguous_order"] == 1
    assert data["counts"]["delivered"] == 1
    assert "submit_succeeded" not in data["counts"]


def test_bad_data_not_a_success():
    row = OPEN | {
        "knowledge_trace": "secret",
        "knowledge_request": {"projection": {"located": True}},
    }
    data = summarize(["bad", "[]", json.dumps(row)])
    assert data["counts"]["malformed"] == 2
    assert data["counts"]["unlinked_events"] == data["counts"]["invalid_sections"] == 1
    assert "secret" not in json.dumps(data)
