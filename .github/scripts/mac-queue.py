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
import sys
from collections import Counter
from datetime import datetime, timezone

from account_macs import mac_jobs, others

ACCOUNT_LIMIT = 5


def age(job, now):
    created = datetime.fromisoformat(job["created_at"].replace("Z", "+00:00"))
    return (now - created).total_seconds()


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
