"""Build a fresh task repository in a slot for one attempt."""

from __future__ import annotations

import hashlib
import shutil
from pathlib import Path

from ..shared.gitcmd import git
from ..shared.leaks import artifacts_present
from ..shared.proc import run_bounded
from .model import SuiteError

COMMIT_ENV = {
    "GIT_AUTHOR_NAME": "Fixture",
    "GIT_AUTHOR_EMAIL": "fixture@example.invalid",
    "GIT_COMMITTER_NAME": "Fixture",
    "GIT_COMMITTER_EMAIL": "fixture@example.invalid",
    "GIT_AUTHOR_DATE": "2026-01-01T00:00:00+00:00",
    "GIT_COMMITTER_DATE": "2026-01-01T00:00:00+00:00",
}


def pinned_aethyme(arm) -> str | None:
    """The directory to put first on PATH, after checking the binary is the pinned one."""
    if not arm.aethyme:
        return None
    binary = Path(arm.aethyme).expanduser().resolve(strict=True)
    with binary.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    if arm.aethyme_sha256 and digest != arm.aethyme_sha256:
        raise SuiteError(f"arm {arm.name}: {binary} is not the pinned aethyme binary")
    return str(binary.parent)


def commit_all(repo: Path, message: str) -> None:
    git("add", "-A", cwd=repo)
    if git("status", "--porcelain", cwd=repo).stdout.strip():
        git("commit", "-q", "--no-verify", "-m", message, cwd=repo, env=COMMIT_ENV)


def run_commands(commands, values: dict, *, cwd: Path, env: dict) -> None:
    """Run suite-declared argv lists, `{name}` placeholders filled in."""
    for command in commands:
        argv = [part.format(**values) for part in command]
        result = run_bounded(argv, cwd=cwd, env=env, timeout=300, capture_output=True, text=True)
        if result.returncode != 0:
            raise RuntimeError(f"{argv[:3]} exited {result.returncode}: {result.stderr[-500:]}")


def make_repository(task, arm, slot: Path, values: dict, env: dict) -> Path:
    """The fixture as a standalone repository, then the arm's own setup, committed."""
    repo = slot / "repo"
    if task.fixture:
        shutil.copytree(
            task.fixture,
            repo,
            dirs_exist_ok=True,
            ignore=shutil.ignore_patterns("__pycache__", "*.pyc"),
        )
    repo.mkdir(exist_ok=True)
    git("init", "-q", "-b", "main", cwd=repo)
    for key, value in (
        ("user.name", "Developer"),
        ("user.email", "developer@example.invalid"),
        ("commit.gpgsign", "false"),
    ):
        git("config", key, value, cwd=repo)
    git(
        "commit",
        "-q",
        "--allow-empty",
        "--no-verify",
        "-m",
        "initial commit",
        cwd=repo,
        env=COMMIT_ENV,
    )
    commit_all(repo, "add project files")
    run_commands(arm.setup, {**values, "repo": str(repo)}, cwd=repo, env=env)
    commit_all(repo, "configure tooling")
    present = artifacts_present(repo)
    if arm.control and present:
        raise SuiteError(f"control arm {arm.name} carries Aethyme or agent files: {present}")
    return repo
