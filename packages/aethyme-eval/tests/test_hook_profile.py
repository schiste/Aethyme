import json

from scripts.hook_profile import evidence


def test_exact_hook_delivery():
    body = {"untrusted_evidence": [{"id": "a", "excerpt": "é"}]}
    frame = {"hookSpecificOutput": {"additionalContext": "note\n" + json.dumps(body)}}
    assert evidence(json.dumps(frame).encode()) == body
    assert evidence(b"") is None


def test_optional_phase_is_paired_or_unknown():
    from test_hook_pairs import sample

    from aethyme_eval.retrieval.hook_pairs import audit

    rows = [r | {"git_processes": 9} for r in sample(0)]
    metrics = audit(rows, 1)["metrics"]["changed"]
    assert metrics["old"]["git_processes"]["median"] == 9
    rows[0].pop("git_processes")
    metrics = audit(rows, 1)["metrics"]["changed"]
    assert all("git_processes" not in metrics[arm] for arm in ("old", "new"))
