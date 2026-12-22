"""CLI requests and bounded JSON-RPC I/O for the read-only collector."""

from __future__ import annotations

import json
import os
import select
import subprocess
import time
from pathlib import Path
from typing import Any


def send(transport, frame, deadline):
    data = json.dumps(frame).encode() + b"\n"
    if len(data) > 65536:
        raise ValueError("knowledge MCP request exceeds line limit")
    view = memoryview(data)
    while view:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([], [transport.input_fd], [], remaining)[1]:
            raise TimeoutError("knowledge MCP request timed out")
        try:
            view = view[os.write(transport.input_fd, view) :]
        except BlockingIOError:
            continue
        except BrokenPipeError:
            raise ValueError("knowledge MCP child closed its input") from None


def exchange(transport, method, params):
    transport.sequence += 1
    deadline = time.monotonic() + transport.timeout
    send(
        transport,
        {"jsonrpc": "2.0", "id": transport.sequence, "method": method, "params": params},
        deadline,
    )
    data = bytearray()
    max_line = 8 * 1024 * 1024
    while b"\n" not in data:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([transport.output_fd], [], [], remaining)[0]:
            raise TimeoutError("knowledge MCP response timed out")
        try:
            chunk = os.read(transport.output_fd, min(65536, max_line + 1 - len(data)))
        except BlockingIOError:
            continue
        if not chunk:
            raise ValueError("knowledge MCP child closed its output")
        data.extend(chunk)
        if len(data) > max_line:
            raise ValueError("knowledge MCP response exceeds line limit")
    if data.count(b"\n") != 1 or not data.endswith(b"\n"):
        raise ValueError("unexpected knowledge MCP output")
    try:
        reply = json.loads(data)
    except (ValueError, RecursionError):
        raise ValueError("invalid knowledge MCP response JSON") from None
    if (
        not isinstance(reply, dict)
        or reply.get("jsonrpc") != "2.0"
        or type(reply.get("id")) is not int
        or reply["id"] != transport.sequence
        or "error" in reply
        or not isinstance(reply.get("result"), dict)
    ):
        raise ValueError("invalid knowledge MCP response envelope")
    return reply["result"]


def request_env() -> dict[str, str]:
    env = {
        k: v
        for k, v in os.environ.items()
        if not k.startswith(("AETHYME_KNOWLEDGE_", "CHAU7_EXPERIMENT_"))
    }
    env.update({"AETHYME_KNOWLEDGE_K4": "1", "AETHYME_KNOWLEDGE_K6": "1"})
    return env


def request(binary: Path, repo: Path, payload: dict[str, Any]) -> dict[str, Any]:
    proc = subprocess.run(
        [str(binary), "knowledge", "request"],
        cwd=repo,
        input=json.dumps(payload) + "\n",
        text=True,
        capture_output=True,
        check=True,
        timeout=20,
        env=request_env(),
    )
    response = json.loads(proc.stdout)
    if response.get("status") not in {"ok", "partial"} or not isinstance(
        response.get("result"), dict
    ):
        raise ValueError(f"knowledge request failed: {response.get('status')}")
    if payload.get("revision") and response.get("revision") != payload["revision"]:
        raise ValueError("knowledge response revision differs from requested pin")
    return response
