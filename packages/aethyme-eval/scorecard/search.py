"""One search call, returned as ``(items, wall seconds, error code)``."""

from __future__ import annotations

import json
import re
import subprocess
import time
from pathlib import Path

from .engines import Engine

TIMEOUT_SECONDS = 120
# A printed span (`── 1. path:3-9 (...)`) or a listed file (`  path:3-9`, `  path`).
PRINTED = re.compile(r"── \d+\. (.+?)(?::(\d+)(?:-(\d+))?)? \(")
LISTED = re.compile(r"  (\S.*?)(?::(\d+)(?:-(\d+))?)?$")
LISTS = ("Documentation (", "Also ranked")
MODES = {"doc-scan": {}, "doc-tracked": {"AETHYME_KNOWLEDGE_K4_INDEX": "tracked"}}


def call(command: list[str], env: dict[str, str], cwd: Path | None = None) -> tuple:
    """Run a JSON command. The error is a code word: stderr may hold local paths."""
    started = time.monotonic()
    try:
        done = subprocess.run(
            command, env=env, cwd=cwd, capture_output=True, text=True,
            timeout=TIMEOUT_SECONDS, check=False,
        )
        payload, error = json.loads(done.stdout), ""
    except subprocess.TimeoutExpired:
        payload, error = {}, "timeout"
    except json.JSONDecodeError:
        payload, error = {}, "unparseable_output"
    return payload, time.monotonic() - started, error


def run_search(engine: Engine, mode: str, repo: Path, question: str) -> tuple:
    """``explore --knowledge search``. Releases without it answer with a plain Explore."""
    env = dict(engine.env, AETHYME_KNOWLEDGE_K4="1", AETHYME_KNOWLEDGE_K4_NATIVE="1", **MODES[mode])
    command = [str(engine.binary), "explore", "--repo", str(repo), "--request", question]
    payload, wall, error = call([*command, "--knowledge", "search", "--max-answer-items", "5"], env)
    if not error and "citations" not in payload:
        error = "unsupported"
    items = [
        (c["path"], [[s["start_line"], s["end_line"]] for s in (c, c.get("also")) if s])
        for c in payload.get("citations") or []
    ]
    index = (payload.get("observability") or {}).get("document_index") or {}
    return items, wall, error, index


def run_brief(engine: Engine, repo: Path, question: str) -> tuple:
    """``knowledge brief`` in a scratch clone that holds the mechanical catalogue."""
    env = dict(engine.env, AETHYME_KNOWLEDGE_K6="1", AETHYME_KNOWLEDGE_K4="1")
    payload, wall, error = call([str(engine.router), "knowledge", "brief", question], env, repo)
    if not error and not payload.get("ok"):
        error = "refused"
    evidence = (payload.get("result") or {}).get("untrusted_evidence") or []
    items = [(c["path"], [[c["start_line"], c["end_line"]]]) for c in evidence]
    return items, wall, error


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


def warm_index(engine: Engine, repo: Path) -> None:
    """Query until the tracked document index is checked and no longer being built."""
    for _ in range(6):
        index = run_search(engine, "doc-tracked", repo, "overview")[3]
        if index.get("checked") and not index.get("built") and not index.get("shared"):
            return
