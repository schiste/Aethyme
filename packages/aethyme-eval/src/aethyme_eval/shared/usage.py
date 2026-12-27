"""Token, call and tool counts from an agent's own session log.

`input` is uncached input, `cached` is input served from the provider cache.
A count the log does not carry is `None`, never zero.
"""

from __future__ import annotations

from .jsonl import read_jsonl

FIELDS = ("input", "cached", "output", "cache_write", "reasoning", "total")
CODEX_TOOL_CALLS = ("function_call", "custom_tool_call", "local_shell_call", "web_search_call")


def add_known(values) -> int | None:
    """The sum, or `None` when there is nothing to add or any part is unknown."""
    values = list(values)
    if not values or any(value is None for value in values):
        return None
    return sum(values)


def claude_usage(records) -> dict | None:
    """Claude repeats a message id once per content block, with that message's usage."""
    messages, tools = {}, set()
    for record in records:
        message = record.get("message")
        if record.get("type") != "assistant" or not isinstance(message, dict):
            continue
        key = message.get("id") or record.get("uuid")
        if key and message.get("usage") and message.get("model") != "<synthetic>":
            messages[key] = message["usage"]
        content = message.get("content")
        for block in content if isinstance(content, list) else []:
            if block.get("type") == "tool_use":
                tools.add(block.get("id"))
    if not messages:
        return None
    usages = messages.values()
    written = add_known(u.get("cache_creation_input_tokens") for u in usages)
    fresh = add_known(u.get("input_tokens") for u in usages)
    result = {
        "input": add_known((fresh, written)),
        "cached": add_known(u.get("cache_read_input_tokens") for u in usages),
        "output": add_known(u.get("output_tokens") for u in usages),
        "cache_write": written,
        "reasoning": None,
    }
    result["total"] = add_known((result["input"], result["cached"], result["output"]))
    return {"kind": "claude", "model_calls": len(messages), "tool_calls": len(tools), **result}


def codex_usage(records) -> dict | None:
    """Codex totals are cumulative: the last one counts, and repeats are not new calls."""
    total, calls, tools, seen = None, 0, 0, False
    for record in records:
        payload = record.get("payload")
        if not isinstance(payload, dict):
            continue
        if record.get("type") == "response_item" and payload.get("type") in CODEX_TOOL_CALLS:
            tools += 1
        if record.get("type") != "event_msg" or payload.get("type") != "token_count":
            continue
        seen = True
        info = payload.get("info") or {}
        current = info.get("total_token_usage")
        if info.get("last_token_usage") and (current is None or current != total):
            calls += 1
        total = current or total
    if not seen or not total:
        return None
    cached, raw = total.get("cached_input_tokens"), total.get("input_tokens")
    result = {
        "input": None if raw is None or cached is None else raw - cached,
        "cached": cached,
        "output": total.get("output_tokens"),
        "cache_write": total.get("cache_write_input_tokens"),
        "reasoning": total.get("reasoning_output_tokens"),
    }
    result["total"] = total.get("total_tokens") or add_known((raw, result["output"]))
    return {"kind": "codex", "model_calls": calls, "tool_calls": tools, **result}


def native_usage(path) -> dict | None:
    """Usage of one Claude Code session log or Codex rollout."""
    records = read_jsonl(path)
    return codex_usage(records) or claude_usage(records)
