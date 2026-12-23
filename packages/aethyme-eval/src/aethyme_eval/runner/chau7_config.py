"""Where Chau7 listens and how to authenticate, read from the user's own configuration."""

from __future__ import annotations

import json
import os
import re
from pathlib import Path

from .chau7 import Chau7Error

REFERENCE = re.compile(r"\$\{(\w+)(:-[^}]*)?\}")


def expand(match: re.Match) -> str:
    """`${NAME}` or `${NAME:-default}` from the environment."""
    return os.environ.get(match[1], (match[2] or ":-")[2:])


def load_endpoint(path=None) -> tuple[str, dict]:
    """`url` and `headers` of `mcpServers.chau7`."""
    path = Path(path or "~/.claude.json").expanduser()
    try:
        table = json.loads(path.read_text(encoding="utf-8"))
        server = table.get("mcpServers", {}).get("chau7", table)
        url = server["url"]
    except (OSError, ValueError, KeyError, AttributeError) as error:
        raise Chau7Error(f"no Chau7 endpoint in {path} ({type(error).__name__})") from None
    headers = server.get("headers", {})
    return url, {key: REFERENCE.sub(expand, value) for key, value in headers.items()}
