"""Git calls whose output is parsed, and the rule that keeps playgrounds standalone."""

from __future__ import annotations

import os
import subprocess
from pathlib import Path

GIT = os.environ.get("BENCH_GIT") or ("/usr/bin/git" if Path("/usr/bin/git").exists() else "git")


def git_env(extra=None) -> dict:
    """The environment for a parsed Git call.

    Inherited `GIT_DIR`-style variables would answer for some other repository,
    and Chau7's Git wrapper rewrites output in agent tabs; both are removed.
    """
    env = {
        key: value
        for key, value in os.environ.items()
        if key not in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR")
    }
    env["CHAU7_CTO_OPTIM_ACTIVE"] = "1"
    env.update(extra or {})
    return env


def git(*args, cwd=None, check=True, env=None) -> subprocess.CompletedProcess:
    proc = subprocess.run(
        [GIT, *args], cwd=cwd, env=git_env(env), text=True, capture_output=True
    )
    if check and proc.returncode != 0:
        raise RuntimeError(f"git {' '.join(args)} in {cwd}: {proc.stderr.strip()}")
    return proc


def refuse_inside_git(dest) -> None:
    """Cardinal rule 1: a playground is its own repository, never part of another."""
    probe = Path(dest).resolve()
    while not probe.is_dir():
        probe = probe.parent
    proc = git("-C", str(probe), "rev-parse", "--show-toplevel", check=False)
    if proc.returncode == 0:
        raise SystemExit(
            f"refusing: {dest} is inside the Git work tree {proc.stdout.strip()}; "
            "the playground must be a standalone repository (never Aethyme itself)"
        )
