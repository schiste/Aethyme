"""What the text of ``explore --format brief`` shows an agent."""

from __future__ import annotations

import re
import subprocess
import time
from pathlib import Path

from .engines import Engine
from .search import TIMEOUT_SECONDS

# A printed span (`── 1. path:3-9 (...)`) or a listed file (`  path:3-9`, `  path`).
PRINTED = re.compile(r"── \d+\. (.+?)(?::(\d+)(?:-(\d+))?)? \(")
LISTED = re.compile(r"  (\S.*?)(?::(\d+)(?:-(\d+))?)?$")
LISTS = ("Documentation (", "Also ranked")


def parse_text(text: str) -> list:
    """Files an agent sees in ``explore --format brief``, in the order printed."""
    items, listing = [], False
    for line in text.splitlines():
        found = PRINTED.match(line) or (LISTED.match(line) if listing else None)
        if found:
            path, start, end = found.groups()
            items.append((path, [[int(start), int(end or start)]] if start else []))
        else:
            listing = line.startswith(LISTS)
    return items


def run_text(engine: Engine, repo: Path, question: str) -> tuple:
    """The text form, which agents are told to use and which prints fewer files."""
    command = [str(engine.binary), "explore", "--repo", str(repo), "--request", question]
    started = time.monotonic()
    try:
        done = subprocess.run(
            [*command, "--format", "brief"], env=engine.env, capture_output=True, text=True,
            timeout=TIMEOUT_SECONDS, check=False,
        )
    except subprocess.TimeoutExpired:
        return [], time.monotonic() - started, "timeout"
    error = "" if done.stdout.startswith("Explore") else "unparseable_output"
    return parse_text(done.stdout), time.monotonic() - started, error
