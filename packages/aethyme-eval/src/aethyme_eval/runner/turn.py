"""Has the agent ended its turn? Decided from the native log, never from a tab's status.

Claude: the last message record is an assistant one that stopped with
`end_turn` (or `stop_sequence`) and every tool call has its result. Codex: the
last task event is `task_complete`.
"""

from __future__ import annotations

from ..shared.jsonl import read_jsonl

LIMIT_WORDS = ("rate limit", "usage limit", "rate_limit", "429", "quota", "hit your limit")


def error_state(text: str) -> str:
    lowered = text.lower()
    return "rate_limited" if any(word in lowered for word in LIMIT_WORDS) else "error"


def claude_state(records: list) -> str:
    """`none`, `working`, `done`, `rate_limited` or `error`."""
    pending, last = set(), None
    for record in records:
        if record.get("isSidechain") or record.get("isMeta"):
            continue
        if record.get("type") not in ("assistant", "user"):
            continue
        last = record
        message = record.get("message") or {}
        content = message.get("content")
        for block in content if isinstance(content, list) else []:
            if block.get("type") == "tool_use":
                pending.add(block.get("id"))
            elif block.get("type") == "tool_result":
                pending.discard(block.get("tool_use_id"))
    if last is None:
        return "none"
    if last.get("isApiErrorMessage"):
        return error_state(str(last.get("error", "")) + str(last.get("message")))
    ended = (last.get("message") or {}).get("stop_reason") in ("end_turn", "stop_sequence")
    return "done" if last["type"] == "assistant" and ended and not pending else "working"


def codex_state(records: list) -> str:
    state = "none"
    for record in records:
        payload = record.get("payload")
        if record.get("type") != "event_msg" or not isinstance(payload, dict):
            continue
        kind = payload.get("type")
        if kind in ("task_started", "user_message"):
            state = "working"
        elif kind == "task_complete":
            state = "done"
        elif kind in ("error", "turn_aborted"):
            state = error_state(str(payload.get("message") or payload.get("reason")))
    return state


def turn_state(cli: str, logs: list) -> str:
    if not logs:
        return "none"
    reader = claude_state if cli == "claude" else codex_state
    return reader(read_jsonl(logs[0]))
