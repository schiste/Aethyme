import json

from scripts.hook_profile import evidence


def test_exact_hook_delivery():
    body = {"untrusted_evidence": [{"id": "a", "excerpt": "é"}]}
    frame = {"hookSpecificOutput": {"additionalContext": "note\n" + json.dumps(body)}}
    assert evidence(json.dumps(frame).encode()) == body
    assert evidence(b"") is None
