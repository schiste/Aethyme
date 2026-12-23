"""Line-delimited JSON logs that another process may still be writing."""

from __future__ import annotations

import json
import os
from pathlib import Path


def read_jsonl(path) -> list:
    """Every complete JSON line of `path`; a missing file or a torn line is skipped."""
    if not path or not Path(path).exists():
        return []
    records = []
    for line in Path(path).read_text(encoding="utf-8", errors="replace").splitlines():
        try:
            records.append(json.loads(line))
        except json.JSONDecodeError:
            continue
    return records


def write_json(path, value) -> None:
    """Replace `path` atomically, so an interrupted writer leaves the old content."""
    path = Path(path)
    partial = path.with_name(path.name + ".partial")
    partial.write_text(json.dumps(value, indent=2, default=str) + "\n", encoding="utf-8")
    os.replace(partial, path)
