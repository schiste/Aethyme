"""A TUI in a Chau7 tab: create the tab, run one command, read the screen, close."""

from __future__ import annotations

from collections import defaultdict
from functools import partial

from .chau7 import Chau7Error, Client
from .chau7_config import load_endpoint
from .command import shell_line


class Chau7Backend:
    name = "chau7"
    headless = False

    def __init__(self, config=None):
        self.endpoint = load_endpoint(config)
        self._new_client = partial(Client, *self.endpoint)
        self.clients = defaultdict(self._new_client)

    def launch(self, spec: dict, record) -> None:
        """`record` persists the tab id before anything runs in it, so it is never orphaned."""
        key = spec["key"]
        # Unlike a resumed tab, a new tab has no owner until creation succeeds.
        client = self.clients.get(key)
        if client is None:
            client = self._new_client()
        tab = client.tool("tab_create", {"directory": spec["cwd"]}).get("tab_id")
        if not tab:
            raise Chau7Error("tab_create returned no tab_id")
        self.clients[key] = client
        record({"tab_id": tab})
        client.tool("tab_exec", {"tab_id": tab, "command": shell_line(spec)})

    def observe(self, spec: dict, handle: dict) -> dict:
        client = self.clients[spec["key"]]
        reply = client.tool("tab_output", {"tab_id": handle["tab_id"], "lines": 40})
        return {"screen": str(reply.get("output", "")), "exited": False}

    def close(self, spec: dict, handle: dict) -> None:
        key = spec["key"]
        self.clients[key].tool("tab_close", {"tab_id": handle["tab_id"], "force": True})
        del self.clients[key]
