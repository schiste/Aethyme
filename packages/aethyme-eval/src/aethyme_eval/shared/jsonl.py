"""Line-delimited JSON logs that another process may still be writing."""

from __future__ import annotations

import json
import os
import tempfile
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


def write_json(path, value, *, private: bool = False, staging_dir: Path | None = None) -> None:
    """Replace `path` atomically, so an interrupted writer leaves the old content."""
    path = Path(path)
    text = json.dumps(value, indent=2, default=str) + "\n"
    if not private:
        partial = path.with_name(path.name + ".partial")
        partial.write_text(text, encoding="utf-8")
        os.replace(partial, path)
        return

    # Create a unique, owner-only file on the same filesystem before
    # writing any launch settings. A later chmod would expose a window.
    stream = tempfile.NamedTemporaryFile(
        mode="w", encoding="utf-8", dir=staging_dir or path.parent,
        prefix=f".{path.name}.", delete=False
    )
    try:
        with stream:
            stream.write(text)
        os.replace(stream.name, path)
    except BaseException:
        Path(stream.name).unlink(missing_ok=True)
        raise
