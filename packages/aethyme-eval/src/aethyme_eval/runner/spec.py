"""Turn a prepared repository into one launchable agent record per seat."""

from __future__ import annotations

import os
import uuid
from pathlib import Path
from typing import TypedDict

from .command import agent_argv
from .machine import digest
from .nativelog import log_home

PARENT_NOTE = (
    "The task repository is the Git repository in the `repo/` subdirectory of your "
    "current directory. Do all your work there.\n\n"
)


class LaunchSeat(TypedDict):
    slot: str
    provider: str
    cwd: str
    repo: str
    prompt: str
    env: dict[str, str]
    path: list[str]
    args: list[str]
    moves: bool


def seats(
    task, provider: str, plan: dict | None, repo: Path, slot: Path, start: str
) -> list[LaunchSeat]:
    """Seat name, provider, directory and prompt for each agent of a trial."""
    if plan is None:
        inside = start == "repo"
        return [
            {
                "slot": "a1",
                "provider": provider,
                "cwd": str(repo if inside else slot),
                "repo": str(repo),
                "prompt": ("" if inside else PARENT_NOTE) + task.prompt,
                "env": {},
                "path": [],
                "args": [],
                "moves": False,
            }
        ]
    return [
        {
            "slot": s["slot"],
            "provider": task.slots[s["slot"]],
            "cwd": s["directory"],
            "repo": plan["repo"],
            "prompt": s["prompt"],
            "env": s.get("env", {}),
            "path": s.get("path_prepend", []),
            "args": s.get("args", []),
            "moves": s.get("moves", False),
        }
        for s in plan["slots"]
    ]


def agent_record(
    seat: LaunchSeat, provider, arm, backend, attempt_dir: Path, pinned: str | None
) -> dict:
    """The persisted record. `launch_env` is dropped from the state once the attempt ends."""
    env = {**provider.env, **arm.env, **seat["env"]}
    if pinned:
        env["AETHYME_BIN"] = str(Path(pinned) / "aethyme")
    path = [*seat["path"], *([pinned] if pinned else [])]
    session = str(uuid.uuid4())
    prompt_file = attempt_dir / f"prompt-{seat['slot']}.md"
    prompt_file.write_text(seat["prompt"], encoding="utf-8")
    fake = getattr(backend, "home", None)
    home = fake / provider.cli if fake else log_home(provider.cli, env)
    return {
        "slot": seat["slot"],
        "provider": provider.name,
        "cli": provider.cli,
        "session_id": session,
        "cwd": seat["cwd"],
        "repo": seat["repo"],
        "prompt": seat["prompt"],
        "prompt_file": str(prompt_file),
        "attempt_dir": str(attempt_dir),
        "argv": agent_argv(provider, session, headless=backend.headless, extra=seat["args"]),
        "provider_args": [*provider.args, *seat["args"]],
        "path": os.pathsep.join(path),
        "env_names": sorted(env),
        "env_digest": digest(sorted(env.items())),
        "launch_env": env,
        "log_home": str(home),
        "moves": seat["moves"],
        "handle": None,
        "outcome": None,
        "detail": None,
        "log_bytes": 0,
        "closed": False,
    }
