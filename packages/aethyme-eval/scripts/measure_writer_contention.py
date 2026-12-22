"""Measure concurrent real broker lease writes on one disposable Git repository."""

import argparse
import hashlib
import json
import statistics
import tempfile
from pathlib import Path

if __package__:
    from .writer_checks import claim_pair, verify_database, verify_leases
    from .writer_fixture import environment, prepare, run, start
else:
    from writer_checks import claim_pair, verify_database, verify_leases
    from writer_fixture import environment, prepare, run, start


def verify_isolation(repo, root, env, sessions, remote_refs, seed_head):
    local_head, _, _ = run(repo, env, "git", "rev-parse", "HEAD")
    refs, _, _ = run(root / "origin.git", env, "git", "show-ref")
    if refs.stdout != remote_refs or local_head.stdout != seed_head:
        raise RuntimeError("Fixture seed or local origin changed")
    branches = set()
    for session, checkout in sessions:
        common, _, _ = run(
            checkout, env, "git", "rev-parse", "--path-format=absolute", "--git-common-dir"
        )
        if Path(common.stdout.strip()).resolve() != (repo / ".git").resolve():
            raise RuntimeError("Sessions did not share Git common metadata")
        branch, _, _ = run(checkout, env, "git", "branch", "--show-current")
        branches.add(branch.stdout.strip())
        (checkout / "shared.txt").write_text(f"fixture writer {session}\n")
    if len(branches) != 2 or (repo / "shared.txt").read_text() != "original\n":
        raise RuntimeError("Worktree isolation failure")
    for session, checkout in sessions:
        if (checkout / "shared.txt").read_text() != f"fixture writer {session}\n":
            raise RuntimeError("Peer worktree changed this writer's file")
        run(checkout, env, "git", "restore", "--", "shared.txt")
        status, _, _ = run(checkout, env, "git", "status", "--porcelain", "--", "shared.txt")
        if status.stdout or (checkout / "shared.txt").read_text() != "original\n":
            raise RuntimeError("Fixture worktree restore failed")


def measure(binary, scratch, rounds):
    if not 1 <= rounds <= 10:
        raise ValueError("rounds must be between 1 and 10")
    with binary.open("rb") as source:
        digest = hashlib.file_digest(source, "sha256").hexdigest()
    with tempfile.TemporaryDirectory(prefix="writer-contention-", dir=scratch) as temporary:
        root = Path(temporary).resolve()
        env = environment(root)
        repo = prepare(root, env)
        remote_refs, _, _ = run(root / "origin.git", env, "git", "show-ref")
        seed_head, _, _ = run(repo, env, "git", "rev-parse", "HEAD")
        sessions = [start(binary, repo, env, root, name) for name in ("writer-one", "writer-two")]
        ids = [session for session, _ in sessions]
        if len(set(ids)) != 2 or len({checkout for _, checkout in sessions}) != 2:
            raise RuntimeError("Distinct sessions and worktrees are required")
        samples = []
        for _ in range(rounds):
            pair = claim_pair(binary, env, sessions)
            verify_leases(binary, repo, env, ids)
            remaining = ids.copy()
            for session, checkout in sessions:
                run(
                    checkout,
                    env,
                    binary,
                    "broker",
                    "advanced",
                    "leases",
                    "release",
                    "shared.txt",
                    "--session",
                    session,
                    "--json",
                )
                remaining.remove(session)
                verify_leases(binary, repo, env, remaining)
            samples.append(pair)
        verify_isolation(repo, root, env, sessions, remote_refs.stdout, seed_head.stdout)
        verify_database(repo)
    walls = [row["wall_ms"] for sample in samples for row in sample["commands"]]
    return {
        "schema": "broker-writer-contention/v1",
        "binary_sha256": digest,
        "workers": 2,
        "rounds": rounds,
        "claims_attempted": rounds * 2,
        "claims_accepted": len(walls),
        "latency_ms": {"median": statistics.median(walls), "max": max(walls)},
        "all_overlaps_observed": True,
        "lease_release_verified": True,
        "worktree_isolation_verified": True,
        "sqlite_quick_check": "ok",
        "samples": samples,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument(
        "--scratch",
        type=Path,
        required=True,
        help="Existing private scratch directory outside any real checkout",
    )
    parser.add_argument("--rounds", type=int, default=3)
    args = parser.parse_args()
    print(json.dumps(measure(args.binary.resolve(), args.scratch.resolve(), args.rounds), indent=2))


if __name__ == "__main__":
    main()
