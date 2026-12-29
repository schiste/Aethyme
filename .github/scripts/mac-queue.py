#!/usr/bin/env python3
"""Say why a workflow run's Mac jobs have no machine, and what to do about it.

usage: mac-queue.py <owner/repo> <run id> [--limit SECONDS]

Prints one line, "<verdict> <reason>":

  ok       no Mac job of the run has waited longer than the limit (300 s)
  restart  they have, and nothing else holds or awaits the account's Macs:
           GitHub may have lost the request, so cancel the run and rerun it
  backlog  other jobs of the account come first. Never restart: a rerun goes
           to the back of the queue
  wait     some Mac jobs of the run did start; restarting would lose them

GitHub runs five macOS jobs of an account at once, over all its repositories.
On 2026-12-29 the five test jobs of v0.8.297 waited 65 minutes while 129 runs of
another repository queued for the same Macs, and a restart did not help.

Reads only, through `gh`. Exits 1 when the run itself cannot be read; an
unreadable repository is named in the reason instead of being ignored.
"""

import argparse
import json
import subprocess
import sys
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone

ACCOUNT_LIMIT = 5
RUNS_PER_REPOSITORY = 30


def gh(path):
    answer = subprocess.run(["gh", "api", path], capture_output=True, text=True)
    if answer.returncode:
        raise OSError(answer.stderr.strip()[:200])
    return json.loads(answer.stdout)


def mac_jobs(repository, run):
    jobs = gh(f"repos/{repository}/actions/runs/{run}/jobs?filter=latest&per_page=100")
    return [j for j in jobs["jobs"] if any("mac" in label.lower() for label in j["labels"])]


def age(job, now):
    created = datetime.fromisoformat(job["created_at"].replace("Z", "+00:00"))
    return (now - created).total_seconds()


def others(repository, run):
    """Unfinished Mac jobs of the account's other runs, and unread repositories.

    Each is (repository, job, whether it is on the same commit). A release's own
    build waits for scarce Apple Silicon machines beside its tests, which run on
    Intel ones: it takes part of the limit once it runs, and is not ahead before.
    """
    owner = repository.split("/")[0]
    commit = gh(f"repos/{repository}/actions/runs/{run}")["head_sha"]
    listing = gh("user/repos?affiliation=owner&sort=pushed&per_page=30")
    names = [r["full_name"] for r in listing if r["owner"]["login"].lower() == owner.lower()]
    unread = set()

    def runs(query):
        name, status = query
        try:
            found = gh(f"repos/{name}/actions/runs?status={status}&per_page={RUNS_PER_REPOSITORY}")
        except OSError:
            unread.add(name)
            return []
        return [(name, r["id"], r["head_sha"] == commit) for r in found["workflow_runs"] if r["id"] != run]

    def jobs(item):
        try:
            return [(item[0], j, item[2]) for j in mac_jobs(*item[:2]) if j["status"] != "completed"]
        except OSError:
            unread.add(item[0])
            return []

    with ThreadPoolExecutor(8) as pool:
        queries = [(n, s) for n in names for s in ("in_progress", "queued")]
        found = sorted({item for part in pool.map(runs, queries) for item in part})
        return [job for part in pool.map(jobs, found) for job in part], sorted(unread)


def verdict(own, rest, unread, limit, now):
    starved = [j for j in own if j["status"] == "queued" and age(j, now) > limit]
    if not starved:
        return "ok", "no Mac job has waited too long"
    longest = int(max(age(j, now) for j in starved) // 60)
    waiting = f"{len(starved)} Mac job(s) without a machine for up to {longest} min"
    if any(j["status"] == "in_progress" or j["conclusion"] == "success" for j in own):
        return "wait", f"{waiting}; others of this run did start"
    first = min(j["created_at"] for j in starved)
    running = [name for name, j, _ in rest if j["status"] == "in_progress"]
    ahead = [
        name
        for name, j, same_commit in rest
        if j["status"] != "in_progress" and not same_commit and j["created_at"] <= first
    ]
    if ahead or len(running) >= ACCOUNT_LIMIT:
        by = ", ".join(f"{name} {count}" for name, count in Counter(running + ahead).most_common(3))
        return "backlog", f"{waiting}; at least {len(ahead)} queued before them and {len(running)} running ({by})"
    note = f"; could not read {', '.join(unread)}" if unread else ""
    return "restart", f"{waiting}; nothing of the account is ahead of them{note}"


def main():
    parser = argparse.ArgumentParser(usage=__doc__.split("\n\n")[1].removeprefix("usage: "))
    parser.add_argument("repository")
    parser.add_argument("run", type=int)
    parser.add_argument("--limit", type=int, default=300)
    args = parser.parse_args()
    now = datetime.now(timezone.utc)
    try:
        own = mac_jobs(args.repository, args.run)
        answer = verdict(own, [], [], args.limit, now)
        # The account is read only when it matters: it takes about 60 requests.
        if answer[0] == "restart":
            answer = verdict(own, *others(args.repository, args.run), args.limit, now)
    except OSError as error:
        print(f"could not read the queue: {error}", file=sys.stderr)
        return 1
    print(*answer)
    return 0


if __name__ == "__main__":
    sys.exit(main())
