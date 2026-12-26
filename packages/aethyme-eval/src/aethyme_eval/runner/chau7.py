"""A minimal MCP client for Chau7's HTTP endpoint: one connection per agent.

The authorization header is read from the configuration, sent, and never
stored, logged or put into an error message.
"""

from __future__ import annotations

import json
import urllib.request


class Chau7Error(RuntimeError):
    """Chau7 is unreachable or refused a call."""


class Client:
    def __init__(self, url: str, headers: dict, timeout: float = 60):
        self.url, self.timeout, self.session, self.number = url, timeout, None, 0
        self.headers = {
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            **headers,
        }

    def send(self, method: str, params: dict, *, notify: bool = False):
        self.number += 1
        body = {"jsonrpc": "2.0", "method": method, "params": params}
        if not notify:
            body["id"] = self.number
        session = {"Mcp-Session-Id": self.session} if self.session else {}
        try:
            request = urllib.request.Request(self.url, json.dumps(body).encode())
            # urllib copies normal headers when following redirects. Credentials
            # and session identifiers belong only to the configured endpoint.
            for key, value in {**self.headers, **session}.items():
                request.add_unredirected_header(key, value)
            with urllib.request.urlopen(request, timeout=self.timeout) as response:
                text = response.read().decode()
                self.session = response.headers.get("Mcp-Session-Id") or self.session
            if not text.strip():
                return None
            if text.startswith(("event", "data")):
                text = text.split("data:", 1)[1]
            reply = json.loads(text)
        except (OSError, ValueError, IndexError) as error:
            self.session = None  # a fresh connection next time
            code = getattr(error, "code", "")
            raise Chau7Error(f"{method} failed: {type(error).__name__} {code}".strip()) from None
        if "error" in reply:
            raise Chau7Error(f"{method} refused")
        return reply.get("result")

    def tool(self, name: str, arguments: dict) -> dict:
        """One tool call. Never retried here: `tab_exec` is not idempotent."""
        if self.session is None:
            self.send(
                "initialize",
                {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {"name": "aethyme-eval-runner", "version": "1"},
                },
            )
            self.send("notifications/initialized", {}, notify=True)
        result = self.send("tools/call", {"name": name, "arguments": arguments}) or {}
        value = result.get("structuredContent")
        if value is None:
            text = "".join(block.get("text", "") for block in result.get("content") or [])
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
        return value
