"""Temporary: the fixture directory, environment and command runner."""
import json, os, shutil, statistics, subprocess, sys, tempfile, time

sides = {"before": sys.argv[1], "after": sys.argv[2]}
HOOKS, PUBLISHES = int(sys.argv[3]), int(sys.argv[4])
base = os.path.realpath(tempfile.mkdtemp())
for name in ("worktrees", "bin"):
    os.makedirs(f"{base}/{name}")
real_git = shutil.which("git")
env = {k: v for k, v in os.environ.items()
       if not (k.startswith("AETHYME") or k in ("CLAUDE_CODE_SESSION_ID", "CODEX_THREAD_ID"))}
env.update(AETHYME_WORKTREE_ROOT=f"{base}/worktrees", AETHYME_HOST_CACHE_DIR=f"{base}/cache",
           AETHYME_HOST_STATE_DIR=f"{base}/host-state", AETHYME_AGENT_PID=str(os.getpid()),
           AETHYME_UPDATE_CHECK="off", AETHYME_CHAU7_MCP_BRIDGE="/__none__")
grant = {"AETHYME_KNOWLEDGE_K6": "1", "AETHYME_KNOWLEDGE_K2": "1"}
with open(f"{base}/bin/git", "w") as shim:
    shim.write(f'#!/bin/sh\necho x >>"$TEST_GIT_LOG"\nexec {real_git} "$@"\n')
os.chmod(f"{base}/bin/git", 0o755)


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as out:
        out.write(text)


def git(root, *args):
    subprocess.run([real_git, "-c", "user.name=t", "-c", "user.email=t@example.invalid",
                    "-c", "commit.gpgsign=false", *args], cwd=root, check=True, capture_output=True)


def run(side, cwd, args, extra=None, text="", count=False, check=True):
    more = dict(extra or {})
    log = f"{base}/git.log"
    if count:
        if os.path.exists(log):
            os.remove(log)
        more.update(PATH=f"{base}/bin:{env['PATH']}", TEST_GIT_LOG=log)
    started = time.perf_counter()
    done = subprocess.run([sides[side], *args], cwd=cwd, env={**env, **more}, input=text,
                          capture_output=True, text=True)
    took = (time.perf_counter() - started) * 1000
    assert not check or done.returncode == 0, (args, done.stdout[-2000:], done.stderr[-2000:])
    children = 0
    if count and os.path.exists(log):
        children = len(open(log).read().splitlines())
    return took, done.stdout, children


