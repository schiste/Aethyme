"""Where Chau7 listens and how to authenticate, read from the user's own configuration."""

from __future__ import annotations

import json
import os
import re
from pathlib import Path
from urllib.parse import urlsplit

from .chau7 import Chau7Error

REFERENCE = re.compile(r"\$\{(\w+)(:-[^}]*)?\}")


def expand(match: re.Match) -> str:
    """`${NAME}` or `${NAME:-default}` from the environment."""
    return os.environ.get(match[1]) or (match[2] or ":-")[2:]


def checked_header(key: str, value: str) -> str:
    if not re.fullmatch(r"[!#$%&'*+.^_`|~0-9A-Za-z-]+", key) or not isinstance(value, str):
        raise Chau7Error("invalid Chau7 header")
    expanded = REFERENCE.sub(expand, value)
    if any(ord(c) < 32 and c != "\t" or ord(c) == 127 for c in expanded):
        raise Chau7Error("invalid Chau7 header")
    expanded.encode("latin-1")  # urllib's HTTP header encoding
    return expanded


def load_endpoint(path=None) -> tuple[str, dict]:
    """`url` and `headers` of `mcpServers.chau7`."""
    path = Path(path or "~/.claude.json").expanduser()
    try:
        table = json.loads(path.read_text(encoding="utf-8"))
        server = table.get("mcpServers", {}).get("chau7", table)
        url = server["url"]
        if not isinstance(url, str) or any(c.isspace() or not c.isprintable() for c in url):
            raise Chau7Error("invalid Chau7 URL")
        endpoint = urlsplit(url)
        if endpoint.scheme not in {"http", "https"} or not endpoint.hostname or endpoint.port == 0:
            raise Chau7Error("invalid Chau7 URL")
        headers = server.get("headers", {})
        if not isinstance(headers, dict):
            raise Chau7Error("invalid Chau7 headers")
        return url, {key: checked_header(key, value) for key, value in headers.items()}
    except (OSError, ValueError, KeyError, AttributeError, TypeError) as error:
        raise Chau7Error(f"invalid Chau7 endpoint in {path} ({type(error).__name__})") from None
