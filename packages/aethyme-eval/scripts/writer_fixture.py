"""Private Git and broker fixture for a bounded writer contention trial."""

import json
import os
import signal
import subprocess
import time
from contextlib import suppress
from pathlib import Path


def environment(root):
    root = root.resolve()
    for name in ("home", "state", "cache", "worktrees", "preparation", "config", "bin"):
        (root / name).mkdir()
    gh = root / "bin/gh"
    gh.write_text("#!/bin/sh\nexit 64\n")
    gh.chmod(0o700)
    return {
        "PATH": f"{gh.parent}:/usr/bin:/bin:/usr/sbin:/sbin",
        "HOME": str(root / "home"),
        "TMPDIR": str(root),
        "XDG_CONFIG_HOME": str(root / "config"),
        "XDG_CACHE_HOME": str(root / "cache"),
        "XDG_DATA_HOME": str(root / "state"),
        "XDG_STATE_HOME": str(root / "state"),
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_CONFIG_GLOBAL": os.devnull,
        "GIT_ALLOW_PROTOCOL": "file",
        "GIT_TERMINAL_PROMPT": "0",
        "GIT_AUTHOR_NAME": "Fixture",
        "GIT_AUTHOR_EMAIL": "fixture@example.invalid",
        "GIT_COMMITTER_NAME": "Fixture",
        "GIT_COMMITTER_EMAIL": "fixture@example.invalid",
        "AETHYME_HOST_STATE_DIR": str(root / "state"),
        "AETHYME_HOST_CACHE_DIR": str(root / "cache"),
        "AETHYME_WORKTREE_ROOT": str(root / "worktrees"),
        "AETHYME_PREPARATION_CACHE_ROOT": str(root / "preparation"),
        "AETHYME_UPDATE_CHECK": "off",
        "AETHYME_AGENT_PID": str(os.getpid()),
        "NO_COLOR": "1",
        "LANG": "C",
        "LC_ALL": "C",
    }


def run(cwd, env, *argv, check=True, rendezvous=None):
    started = time.monotonic_ns()
    with subprocess.Popen(
        argv,
        cwd=cwd,
        env=env,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        stdin=subprocess.DEVNULL,
        start_new_session=True,
    ) as child:
        try:
            if rendezvous is not None:
                rendezvous.wait(timeout=10)
                if child.poll() is not None:
                    raise RuntimeError("A writer exited before both children were running")
            stdout, stderr = child.communicate(timeout=30)
        except BaseException:
            with suppress(ProcessLookupError):
                os.killpg(child.pid, signal.SIGKILL)
            child.communicate()
            raise
        process = subprocess.CompletedProcess(argv, child.returncode, stdout, stderr)
    ended = time.monotonic_ns()
    if check and process.returncode:
        raise RuntimeError(
            f"{argv[:3]}: {process.returncode}: {(process.stdout + process.stderr)[-1500:]}"
        )
    return process, started, ended


def prepare(root, env):
    repo = root / "repository"
    repo.mkdir()
    (repo / "shared.txt").write_text("original\n")
    (repo / ".gitignore").write_text(".aethyme/*\n!.aethyme/config.toml\n")
    (repo / ".aethyme").mkdir()
    (repo / ".aethyme/config.toml").write_text(
        '[promote]\nmode = "verify-only"\n[delivery]\npush_session_branches = false\n'
        "[cleanup]\nauto_remove = false\n"
    )
    run(repo, env, "git", "init", "--template=", "-qb", "main")
    run(repo, env, "git", "add", ".")
    run(repo, env, "git", "commit", "-qm", "Seed isolated fixture")
    remote = root / "origin.git"
    run(root, env, "git", "clone", "--bare", "-q", str(repo), str(remote))
    run(repo, env, "git", "remote", "add", "origin", str(remote))
    run(repo, env, "git", "fetch", "-q", "origin")
    run(repo, env, "git", "symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main")
    return repo


def start(binary, repo, env, root, name):
    result, _, _ = run(
        repo,
        env,
        binary,
        "broker",
        "start",
        "--new",
        "--task",
        name,
        "--short-name",
        name,
        "--agent",
        "Fixture <fixture@example.invalid>",
        "--json",
    )
    info = json.loads(result.stdout)
    checkout = Path(info["worktree_path"]).resolve()
    if not checkout.is_relative_to(root / "worktrees") or not (checkout / ".git").is_file():
        raise RuntimeError("Unexpected broker worktree location or metadata")
    return str(info["id"]), checkout
