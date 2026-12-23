"""Find an agent's own session log and read what it says about the turn."""

from __future__ import annotations

import os
from pathlib import Path

from ..shared.jsonl import read_jsonl


def log_home(cli: str, env: dict) -> Path:
    variable, default = {
        "claude": ("CLAUDE_CONFIG_DIR", "~/.claude"),
        "codex": ("CODEX_HOME", "~/.codex"),
    }[cli]
    return Path(env.get(variable) or os.environ.get(variable) or default).expanduser()


def codex_rollouts(home: Path, cwd: str | None, prompt: str, since: float) -> list[Path]:
    """The rollout that received this prompt in this directory, then its subagents."""
    primary, others = None, []
    for path in sorted((home / "sessions").rglob("rollout-*.jsonl")):
        if path.stat().st_mtime < since - 5:
            continue
        records = read_jsonl(path)
        meta = next(
            (r.get("payload") or {} for r in records if r.get("type") == "session_meta"), None
        )
        moved = cwd is None
        if not meta or not (
            moved or os.path.realpath(meta.get("cwd", "")) == os.path.realpath(cwd)
        ):
            continue
        if meta.get("parent_thread_id"):
            others.append((meta["parent_thread_id"], path))
        elif any(
            prompt.strip() in str(block.get("text", ""))
            for r in records
            if (r.get("payload") or {}).get("role") == "user"
            for block in r["payload"].get("content") or []
        ):
            primary = (meta.get("id"), path)
    if primary is None:
        return []
    return [primary[1], *[path for parent, path in others if parent == primary[0]]]


def find_logs(spec: dict) -> list[Path]:
    """Primary log first. Claude is found by the chosen session id."""
    home = Path(spec["log_home"])
    if spec["cli"] == "codex":
        cwd = None if spec.get("moves") else spec["cwd"]
        return codex_rollouts(home, cwd, spec["prompt"], spec["started"])
    primary = sorted((home / "projects").glob(f"*/{spec['session_id']}.jsonl"))[:1]
    if not primary:
        return []
    return [*primary, *sorted(primary[0].with_suffix("").glob("subagents/*.jsonl"))]
