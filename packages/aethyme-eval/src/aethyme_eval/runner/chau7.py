"""A minimal MCP client for Chau7's HTTP endpoint: one connection per agent.

The authorization header is read from the configuration, sent, and never
stored, logged or put into an error message.
"""

from __future__ import annotations

import json
import urllib.request

from .chau7_response import Chau7Error, decode_reply, decode_tool


class Client:
    def __init__(self, url: str, headers: dict, timeout: float = 60):
        self.url, self.timeout, self.session, self.number = url, timeout, None, 0
        self.headers = {
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            **headers,
        }

    def send(self, method: str, params: dict, *, notify: bool = False) -> dict | None:
        self.number += 1
        request_id = None if notify else self.number
        body = {"jsonrpc": "2.0", "method": method, "params": params}
        if not notify:
            body["id"] = request_id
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
            return decode_reply(text, method, request_id)
        except (OSError, ValueError, IndexError) as error:
            self.session = None  # a fresh connection next time
            code = getattr(error, "code", "")
            raise Chau7Error(f"{method} failed: {type(error).__name__} {code}".strip()) from None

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
        result = self.send("tools/call", {"name": name, "arguments": arguments})
        try:
            if result is None:
                raise ValueError("missing tool result")
            return decode_tool(name, result)
        except ValueError:
            self.session = None
            raise Chau7Error(f"{name} returned invalid content") from None
