"""The Codex log search must not read other sessions' logs, which reach gigabytes."""

import json
import os

from aethyme_eval.runner.nativelog import codex_rollouts


def rollout(home, name, cwd, prompt):
    path = home / "sessions" / f"rollout-{name}.jsonl"
    path.parent.mkdir(parents=True, exist_ok=True)
    user = {"role": "user", "content": [{"text": prompt}]}
    records = [
        {"type": "session_meta", "payload": {"id": name, "cwd": str(cwd)}},
        {"type": "response_item", "payload": user},
    ]
    path.write_text("".join(json.dumps(r) + "\n" for r in records), encoding="utf-8")
    return path


def test_large_logs_of_other_sessions_are_not_read(tmp_path):
    mine, other = tmp_path / "mine", tmp_path / "other"
    wanted = rollout(tmp_path, "a", mine, "do it")
    large = rollout(tmp_path, "b", other, "do it")
    os.truncate(large, 1 << 36)  # sparse: reading it whole would exhaust memory
    assert codex_rollouts(tmp_path, str(mine), "do it", 0) == [wanted]


def test_prompt_far_into_a_log_is_not_a_match(tmp_path):
    path = rollout(tmp_path, "a", tmp_path, "something else")
    with path.open("a", encoding="utf-8") as log:
        log.write("{}\n" * 100)
        late = {"role": "user", "content": [{"text": "do it"}]}
        log.write(json.dumps({"type": "response_item", "payload": late}) + "\n")
    assert codex_rollouts(tmp_path, str(tmp_path), "do it", 0) == []
