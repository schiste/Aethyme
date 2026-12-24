"""Temporary: cost of an ordinary command's open, before and after."""
import concurrent.futures, fcntl, json, os, sqlite3, statistics, subprocess, sys, time
from pathlib import Path

SESSIONS, HISTORY, PENDING, SAMPLES = 80, 20000, 120, 40
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from fixture import fixture, run
from measure import rows, sample, stamp_overdue


def chain(env, repo, binary):
    """Overdue work and five commands at once: one check, at most one worker."""
    time.sleep(40)
    stamp_overdue(repo)
    before = len(rows(repo))
    with concurrent.futures.ThreadPoolExecutor(5) as pool:
        list(pool.map(lambda i: run(env, repo, binary, "broker", "advanced", "leases", "claim",
                                    f"f{150 + i}.txt", "--session", "1"), range(5)))
    time.sleep(20)
    commands = [r["command"] for r in rows(repo)[before:]]
    return {name: commands.count(name) for name in sorted(set(commands))}


def main():
    label, binary, root = sys.argv[1], sys.argv[2], Path(sys.argv[3])
    env, repo = fixture(root, binary)
    time.sleep(45)
    run_dir = root / "state/run"
    run_dir.mkdir(parents=True, exist_ok=True)
    # Another repository's worker holds the host slot: the busy case measured.
    with open(run_dir / "gc-artifact-worker-host.lock", "a") as held:
        fcntl.flock(held, fcntl.LOCK_EX)
        result = {"label": label, "ordinary": sample(env, repo, binary, False)}
        if label.startswith("after"):
            result["claiming"] = sample(env, repo, binary, True)
    if label.startswith("after"):
        result["chain"] = chain(env, repo, binary)
    print("RESULT " + json.dumps(result))


main()
