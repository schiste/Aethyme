"""Which files mark a repository as carrying agent tooling, and where their paths show up."""

from __future__ import annotations

import re
from pathlib import Path
from typing import Any

GENERATED_ARTIFACTS = (".codex", ".aethyme", ".chau7", ".claude", "AGENTS.md", "CLAUDE.md")
PATH_LEAK_MARKERS = (*GENERATED_ARTIFACTS, "graph_store.redb")
_PATH_PREFIX = r"(?:^|[\s'\"`({\[<:=!,/])(?:\./)?"
_PATH_SUFFIX = r"(?:/|$|[\s'\"`)}\]>:;,.])"
_PATH_LEAK_PATTERNS = {
    marker: re.compile(_PATH_PREFIX + re.escape(marker) + _PATH_SUFFIX)
    for marker in PATH_LEAK_MARKERS
}


def artifacts_present(repo) -> list[str]:
    return [name for name in GENERATED_ARTIFACTS if (Path(repo) / name).exists()]


def matched_path_leak_markers(value: str) -> list[str]:
    return [marker for marker in PATH_LEAK_MARKERS if _PATH_LEAK_PATTERNS[marker].search(value)]


def leak_excerpt(value: str, marker: str) -> str:
    index = value.find(marker)
    if index < 0:
        return value[:120]
    start = max(0, index - 40)
    end = min(len(value), index + len(marker) + 80)
    prefix = "..." if start > 0 else ""
    suffix = "..." if end < len(value) else ""
    return f"{prefix}{value[start:end]}{suffix}"


def collect_path_leaks(value: Any, source: str, *, path: str = "$") -> list[dict[str, str]]:
    if isinstance(value, str):
        return [
            {"source": source, "path": path, "marker": marker,
             "excerpt": leak_excerpt(value, marker)}
            for marker in matched_path_leak_markers(value)
        ]
    leaks: list[dict[str, str]] = []
    if isinstance(value, list):
        for index, item in enumerate(value):
            leaks.extend(collect_path_leaks(item, source, path=f"{path}[{index}]"))
    elif isinstance(value, dict):
        for item_key, item in value.items():
            leaks.extend(collect_path_leaks(item, source, path=f"{path}.{item_key}"))
    return leaks
