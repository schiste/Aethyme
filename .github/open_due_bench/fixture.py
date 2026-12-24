"""Temporary: cost of an ordinary command's open, before and after."""
import concurrent.futures, fcntl, json, os, sqlite3, statistics, subprocess, sys, time
from pathlib import Path

SESSIONS, HISTORY, PENDING, SAMPLES = 80, 20000, 120, 40


def run(env, repo, binary, *args):
    started = time.perf_counter()
    done = subprocess.run([binary, *args], cwd=repo, env=env, capture_output=True, text=True, timeout=600)
    if done.returncode:
        sys.exit(f"{args}: {done.stdout}\n{done.stderr}")
    return (time.perf_counter() - started) * 1000


def fixture(root, binary):
    home, repo = root / "home", root / "repo"
    for path in (home, repo):
        path.mkdir(parents=True)
    env = {"HOME": str(home), "PATH": os.environ["PATH"], "AETHYME_HOST_STATE_DIR": str(root / "state"),
           "GIT_AUTHOR_NAME": "b", "GIT_AUTHOR_EMAIL": "b@example.invalid",
           "GIT_COMMITTER_NAME": "b", "GIT_COMMITTER_EMAIL": "b@example.invalid"}
    (repo / ".aethyme").mkdir()
    (repo / ".aethyme/config.toml").write_text("[cleanup]\nauto_remove = true\n[worktrees]\nmax_checkouts = 0\n")
    (repo / ".gitignore").write_text(".aethyme/*\n!.aethyme/config.toml\n")
    for i in range(200):
        (repo / f"f{i}.txt").write_text("x\n" * 50)
    for args in (["init", "-q", "-b", "main"], ["add", "."], ["commit", "-qm", "init"]):
        subprocess.run(["git", *args], cwd=repo, env=env, check=True)
    for i in range(SESSIONS):
        run(env, repo, binary, "broker", "start", "--task", f"task {i}", "--short-name", f"s{i}",
            "--agent", "bench <b@example.invalid>")
    run(env, repo, binary, "broker", "finish", "--session", str(SESSIONS))
    history(repo / ".aethyme/broker.db")
    return env, repo


def history(path):
    """Clone the finished session into a long history with a few pending requests."""
    db = sqlite3.connect(path, timeout=60)
    db.row_factory = sqlite3.Row
    session = dict(db.execute("SELECT * FROM sessions WHERE id=?", (SESSIONS,)).fetchone())
    request = db.execute("SELECT * FROM closed_checkout_cleanup_requests WHERE session_id=?", (SESSIONS,)).fetchone()
    now = int(time.time() * 1000)
    request = dict(request) if request else {"requested_at_ms": now, "not_before_ms": now, "last_progress_at_ms": now,
                                             "compact_requested_at_ms": None, "compact_retry_after_ms": None,
                                             "compact_completed_at_ms": None}

    def insert(table, row):
        db.execute(f"INSERT INTO {table} ({','.join(row)}) VALUES ({','.join('?' * len(row))})", list(row.values()))

    for n in range(HISTORY):
        ident, pending = 1000 + n, n < PENDING
        state = "closed" if pending else "cleaned"
        insert("sessions", {**session, "id": ident, "status": "cleaned", "cleanup_state": state, "origin": "spawned",
                            "worktree_path": f"{session['worktree_path']}-h{n}", "task": "history " * 250})
        insert("closed_checkout_cleanup_requests", {**request, "session_id": ident,
               "not_before_ms": now + 86_400_000, "completed_at_ms": None if pending else now})
    db.commit()
    db.close()
