import json

from aethyme_eval.retrieval.outcomes import summarize

HOOK = {
    "ts": 1, "command": "hook.UserPromptSubmit", "session_id": 9, "hook_delivery": "context",
    "knowledge_delivery": {"status": "verify_revision", "mode": "replace", "included": 2},
}
SUBMIT = {"ts": 2, "session_id": 9, "command": "submit", "exit": 0, "outcome": "succeeded"}


def test_only_first_later_submission_in_same_session():
    rows = [SUBMIT, HOOK, SUBMIT | {"ts": 3, "exit": 1}, HOOK | {"session_id": 8},
            HOOK | {"ts": 0}, SUBMIT | {"ts": 1}, SUBMIT | {"command": "submit.prepare"}]
    report = summarize(map(json.dumps, rows))
    assert report["successful_outcomes"] == report["joined_windows"] == 1
    assert report["unjoined_windows"] == 2


def test_bad_input_and_failed_or_incomplete_events_are_never_success():
    rows = [HOOK, SUBMIT | {"exit": 3, "outcome": "refused", "message": "secret"},
            HOOK | {"ts": 3}, SUBMIT | {"ts": 4, "exit": None}, HOOK | {"session_id": None}]
    report = summarize(["{bad", "null", *map(json.dumps, rows)])
    assert report["error_outcomes"] == report["unknown_outcomes"] == 1
    assert report["successful_outcomes"] == report["unjoined_windows"] == 0
    assert "secret" not in json.dumps(report)
