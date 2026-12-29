"""Read which jobs of an account hold or await GitHub's Mac machines.

Used by mac-queue.py. Reads only, through `gh`; a failed request is an OSError.
"""

import json
import subprocess
from concurrent.futures import ThreadPoolExecutor

RUNS_PER_REPOSITORY = 30


def gh(path):
    answer = subprocess.run(["gh", "api", path], capture_output=True, text=True)
    if answer.returncode:
        raise OSError(answer.stderr.strip()[:200])
    return json.loads(answer.stdout)


def mac_jobs(repository, run):
    jobs = gh(f"repos/{repository}/actions/runs/{run}/jobs?filter=latest&per_page=100")
    return [j for j in jobs["jobs"] if any("mac" in label.lower() for label in j["labels"])]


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
