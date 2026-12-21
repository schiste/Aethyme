"""Isolate CLI invocations and the lifetime of a single read-only MCP child."""

from __future__ import annotations

import json
import os
import subprocess
import time
from pathlib import Path
from typing import Any

if __package__:
    from .reader_wire import exchange, send
else:
    from reader_wire import exchange, send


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


class PersistentRequest:
    """Sequential, bounded JSON-RPC requests to the local read-only service."""

    def __init__(self, binary: Path, repo: Path, timeout: float = 20):
        self.binary = binary
        self.repo = repo
        self.timeout = timeout
        self.sequence = 0

    def __enter__(self):
        self.proc = subprocess.Popen(
            [str(self.binary), "knowledge", "mcp"],
            cwd=self.repo,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            env=request_env(),
            bufsize=0,
        )
        try:
            self.input_fd = self.proc.stdin.fileno()
            self.output_fd = self.proc.stdout.fileno()
            os.set_blocking(self.input_fd, False)
            os.set_blocking(self.output_fd, False)
            reply = exchange(
                self,
                "initialize",
                {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {"name": "aethyme-eval", "version": "1"},
                },
            )
            if reply.get("protocolVersion") != "2025-06-18":
                raise ValueError("unsupported knowledge MCP protocol")
            send(
                self,
                {"jsonrpc": "2.0", "method": "notifications/initialized"},
                time.monotonic() + self.timeout,
            )
        except BaseException:
            self.__exit__(None, None, None)
            raise
        return self

    def __exit__(self, *_):
        self.proc.stdin.close()
        self.proc.stdout.close()
        try:
            self.proc.wait(timeout=1)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait(timeout=2)

    def __call__(self, payload):
        if payload.get("operation") not in {"capabilities", "search"}:
            raise ValueError("unsupported collector operation")
        reply = exchange(self, "tools/call", {"name": "knowledge", "arguments": payload})
        content = reply.get("content")
        if (
            reply.get("isError") is not False
            or not isinstance(content, list)
            or len(content) != 1
            or not isinstance(content[0], dict)
            or content[0].get("type") != "text"
            or not isinstance(content[0].get("text"), str)
        ):
            raise ValueError("invalid knowledge MCP tool response")
        try:
            response = json.loads(content[0]["text"])
        except (ValueError, RecursionError):
            raise ValueError("invalid knowledge MCP tool JSON") from None
        if (
            not isinstance(response, dict)
            or type(response.get("schema_version")) is not int
            or response["schema_version"] != 1
            or response.get("ok") is not True
            or response.get("status") not in ("ok", "partial")
            or not isinstance(response.get("result"), dict)
            or not isinstance(response.get("revision"), str)
            or not response["revision"]
        ):
            raise ValueError("invalid knowledge MCP result schema")
        if payload.get("revision") and response["revision"] != payload["revision"]:
            raise ValueError("knowledge response revision differs from requested pin")
        return response
