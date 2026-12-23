"""Synthetic native logs in each CLI's format, for the fake backend."""

from __future__ import annotations

import json
import time
from pathlib import Path


def claude_records(spec: dict, kind: str) -> list[dict]:
    usage = {
        "input_tokens": 10,
        "output_tokens": 5,
        "cache_read_input_tokens": 100,
        "cache_creation_input_tokens": 1,
    }
    content = [{"type": "text", "text": "DONE"}]
    if kind in ("approval", "hang", "slow"):
        content = [{"type": "tool_use", "id": "tool-1"}]
    message = {
        "id": "m1",
        "content": content,
        "stop_reason": "tool_use" if content[0]["type"] == "tool_use" else "end_turn",
    }
    if kind != "no_tokens":
        message["usage"] = usage
    records = [
        {"type": "user", "message": {"content": spec["prompt"]}},
        {"type": "assistant", "message": message},
    ]
    if kind == "rate":
        records.append(
            {
                "type": "assistant",
                "isApiErrorMessage": True,
                "error": "rate_limit",
                "message": {"content": []},
            }
        )
    return records


def codex_records(spec: dict, kind: str) -> list[dict]:
    meta = {"id": spec["session_id"], "cwd": spec["cwd"]}
    prompt = {"role": "user", "content": [{"text": spec["prompt"]}]}
    records = [
        {"type": "session_meta", "payload": meta},
        {"type": "response_item", "payload": prompt},
        {"type": "event_msg", "payload": {"type": "task_started"}},
    ]
    if kind != "no_tokens":
        total = {"input_tokens": 111, "cached_input_tokens": 100, "output_tokens": 5}
        records.append(
            {
                "type": "event_msg",
                "payload": {
                    "type": "token_count",
                    "info": {"last_token_usage": total, "total_token_usage": total},
                },
            }
        )
    if kind == "rate":
        records.append(
            {"type": "event_msg", "payload": {"type": "error", "message": "usage limit reached"}}
        )
    elif kind not in ("approval", "hang", "slow"):
        records.append({"type": "event_msg", "payload": {"type": "task_complete"}})
    return records


def write_log(spec: dict, kind: str) -> Path:
    home = Path(spec["log_home"])
    if spec["cli"] == "claude":
        path = home / "projects" / "fake" / f"{spec['session_id']}.jsonl"
        records = claude_records(spec, kind)
    else:
        path = home / "sessions" / time.strftime("%Y") / f"rollout-{spec['session_id']}.jsonl"
        records = codex_records(spec, kind)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("".join(json.dumps(r) + "\n" for r in records), encoding="utf-8")
    return path
