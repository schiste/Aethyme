"""Decode the JSON-RPC envelope before exposing a tool payload to the runner."""

from __future__ import annotations

import json


class Chau7Error(RuntimeError):
    """Chau7 is unreachable or refused a call."""


def decode_reply(text: str, method: str, request_id: int | None) -> dict | None:
    if request_id is None and not text.strip():
        return None
    if text.startswith(("event", "data")):
        text = text.split("data:", 1)[1]
    reply = json.loads(text)
    if not isinstance(reply, dict) or reply.get("jsonrpc") != "2.0":
        raise ValueError("invalid RPC envelope")
    # Booleans compare equal to integer IDs in Python.
    if type(reply.get("id")) is not type(request_id) or reply.get("id") != request_id:
        raise ValueError("wrong RPC response ID")
    if ("error" in reply) == ("result" in reply):
        raise ValueError("expected exactly one RPC outcome")
    if "error" in reply:
        raise Chau7Error(f"{method} refused")
    result = reply["result"]
    if request_id is None and result is None:
        return None
    if not isinstance(result, dict):
        raise ValueError("invalid RPC result")
    return result


def decode_tool(name: str, result: dict) -> dict:
    if not isinstance(result.get("isError", False), bool):
        raise ValueError("invalid tool error flag")
    value = result.get("structuredContent")
    if value is None:
        blocks = result.get("content", [])
        if not isinstance(blocks, list) or not all(
            isinstance(block, dict) and isinstance(block.get("text", ""), str)
            for block in blocks
        ):
            raise ValueError("invalid tool content")
        text = "".join(block.get("text", "") for block in blocks)
        try:
            value = json.loads(text)
        except ValueError:
            value = {"text": text}
    if not isinstance(value, dict):
        value = {"items": value}
    if result.get("isError") or value.get("error"):
        # Failure details are persisted. Never copy arbitrary server text.
        reason = value.get("error") or value.get("text")
        detail = ": tab limit reached" if reason == "tab limit reached" else ""
        raise Chau7Error(f"{name} refused{detail}")
    if name == "tab_create":
        tab = value.get("tab_id")
        if not ((isinstance(tab, str) and tab.strip()) or (type(tab) is int and tab)):
            raise ValueError("invalid tab identifier")
    return value
