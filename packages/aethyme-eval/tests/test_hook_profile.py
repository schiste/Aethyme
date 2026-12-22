import json
import os
from types import SimpleNamespace

from scripts.hook_profile import evidence, git_children, invoke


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


def test_no_git_child_is_zero_and_no_record_is_unknown():
    assert git_children({"phase_counts": {"broker_open": 1}}, "phase_counts") == 0
    assert git_children({"phase_counts": {"subprocess_git": 4}}, "phase_counts") == 4
    assert git_children({}, "phase_counts") is None


def test_each_arm_runs_its_own_shim_and_warm_setting(tmp_path):
    log = tmp_path / "metrics.jsonl"
    log.write_text("")
    row = (
        '{"command":"hook.UserPromptSubmit","knowledge_trace":"%s","session_id":7,'
        '"output_bytes":0,"cpu_ms":{"user":1},"peak_rss_bytes":1,"duration_ms":2,'
        '"hook_shim_lead_ms":3,"phase_counts":{"broker_open":1},'
        '"phase_timings_ms":{"broker_open":1},"hook_delivery":"silent",'
        '"knowledge_coverage":{},"knowledge_delivery":{"mode":"unchanged","included":0}}'
    )
    ran = tmp_path / "ran"
    for name in ("old.sh", "new.sh"):
        (tmp_path / name).write_text(
            f'cat >/dev/null\necho "{name} $AETHYME_KNOWLEDGE_WARM_SCOPE" >>"{ran}"\n'
            f"printf '{row}\\n' \"$AETHYME_KNOWLEDGE_TRACE\" >>\"{log}\"\n"
        )
    binary = tmp_path / "aethyme"
    binary.write_text("")
    args = SimpleNamespace(
        old=binary,
        new=binary,
        hook=tmp_path / "new.sh",
        old_hook=tmp_path / "old.sh",
        old_warm=False,
        log=log,
        session="7",
    )
    with open(os.devnull, "w") as discard:
        for arm in ("old", "new"):
            seen, _ = invoke(args, arm, "repeat", "q", discard, discard)
            assert (seen["shim_lead"], seen["git_processes"]) == (3, 0)
        args.old_warm, args.old_hook = True, None
        invoke(args, "old", "repeat", "q", discard, discard)
    assert ran.read_text().split("\n")[:3] == ["old.sh 0", "new.sh 1", "new.sh 1"]
