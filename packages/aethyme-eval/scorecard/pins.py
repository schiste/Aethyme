"""Pinned clones of the question repositories at the devset heads."""

from __future__ import annotations

import json
import os
import subprocess
from pathlib import Path

HERE = Path(__file__).resolve().parent
PINS = json.loads((HERE / "pins.json").read_text(encoding="utf-8"))


def git(repo: Path, *args: str, check: bool = True) -> subprocess.CompletedProcess[str]:
    """Git without hooks, lazy fetching or LFS downloads."""
    env = dict(os.environ, GIT_NO_LAZY_FETCH="1", GIT_LFS_SKIP_SMUDGE="1")
    command = ["git", "-c", "core.hooksPath=/dev/null", "-C", str(repo), *args]
    done = subprocess.run(command, capture_output=True, text=True, env=env, check=False)
    if check and done.returncode:
        raise SystemExit(f"git {args[0]} failed in {repo.name}: {done.stderr.strip()[-600:]}")
    return done


def verify(clone: Path, head: str) -> int:
    """Refuse a clone at the wrong commit or with missing files; return the file count."""
    actual = git(clone, "rev-parse", "HEAD").stdout.strip()
    if actual != head:
        raise SystemExit(f"{clone.name}: pinned clone is at {actual[:10]}, expected {head[:10]}")
    missing = [path for path in git(clone, "ls-files", "-z", "-d").stdout.split("\0") if path]
    if missing:
        raise SystemExit(
            f"{clone.name}: {len(missing)} tracked files are missing from the pinned clone"
            " (a partial source clone does this). Remove the clone and prepare it from a"
            " complete source."
        )
    return git(clone, "ls-files", "-z").stdout.count("\0")


def find_source(name: str, head: str, sources: dict[str, str], roots: list[Path]) -> Path | None:
    """A local repository that already holds the pinned commit."""
    candidates = [Path(sources[name]).expanduser()] if name in sources else []
    for root in roots:
        candidates += [root / alias for alias in PINS["aliases"].get(name, [name])]
    for path in candidates:
        if path.is_dir() and not git(path, "cat-file", "-e", f"{head}^{{commit}}", check=False).returncode:
            return path
    return None


def prepare(name: str, pinned: Path, sources: dict[str, str], roots: list[Path], remote: str) -> int:
    """Clone ``name`` at its pin unless present, then verify it. Never edits an existing clone."""
    head = PINS["heads"][name]
    clone = pinned / name
    if not (clone / ".git").exists():
        pinned.mkdir(parents=True, exist_ok=True)
        source = find_source(name, head, sources, roots)
        if source:
            git(pinned, "clone", "-q", "--shared", "--no-checkout", str(source), name)
        elif remote:
            git(pinned, "init", "-q", name)
            git(clone, "fetch", "-q", "--no-tags", "--depth=1", f"{remote}/{name}.git", head)
        else:
            raise SystemExit(
                f"{name}: no local source holds {head[:10]}; pass --source {name}=PATH"
                " or --remote-base URL"
            )
        git(clone, "checkout", "-q", "--detach", head)
    return verify(clone, head)
