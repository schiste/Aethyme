"""Temporary: prompt and session start of both builds on one fixture."""
import json

from common import HOOKS, base, git, grant, run, sides, write
from report import counts, report

# The hook fixture: the delivery test's repository, with an origin.
repo = f"{base}/repo"
for path, body in [(".gitignore", "/.aethyme/\n"),
                   ("docs/quota.md", "The mirror refuses uploads above the quota.\n"),
                   ("docs/leases.md", "A lease conflict informs the peer and blocks nothing.\n"),
                   ("src/mirror/quota.rs", "\n"), ("src/lease.rs", "\n")]:
    write(f"{repo}/{path}", body)
git(repo, "init", "-q", "-b", "main")
git(repo, "add", "-A")
git(repo, "commit", "-qm", "source")
git(repo, "clone", "-q", "--bare", repo, f"{base}/origin.git")
git(repo, "remote", "add", "origin", f"{base}/origin.git")
git(repo, "fetch", "-q", "origin")
git(repo, "remote", "set-head", "origin", "main")
git(repo, "branch", "-q", "--set-upstream-to=origin/main")
selection = {"domain": "product", "documents": [
    {"slug": s, "title": t, "language": "en", "path": f"docs/{s}.md", "first": 1, "last": 1}
    for s, t in [("quota", "Mirror quota"), ("leases", "Path leases")]]}
token = "preview"
for _ in range(2):
    reply = json.loads(run("before", repo, ["knowledge", "curate", "--allow-write", "initial", token],
                           grant, json.dumps(selection))[1])
    if token == "preview":
        token, selection = reply["result"]["candidate_revision"], reply["result"]["selection"]
git(repo, "add", "-f", ".aethyme/knowledge")
git(repo, "commit", "-qm", "catalogue")
git(repo, "push", "-q", "origin", "main")
write(f"{repo}/.aethyme/config.toml", "[knowledge]\nenabled = true\n")
started = json.loads(run("before", repo, ["broker", "start", "--task", "change the mirror quota",
                                          "--short-name", "quota", "--json"],
                         {"CLAUDE_CODE_SESSION_ID": "conversation-one"})[1])
work = (started.get("session") or {}).get("worktree_path") or started["worktree_path"]


def hook(side, name, event, count=False):
    return run(side, work, ["hook", name, "--repo", work], None, json.dumps(event), count)


def start(side, who, count=False):
    return hook(side, "SessionStart", {"session_id": who, "source": "startup"}, count)


holder = {"session_id": "holder", "prompt": "mirror quota"}
start("before", "holder")
for who in ("warm-a", "warm-b"):
    for side in sides:
        start(side, f"{who}-{side}")
same = {}
for name, event in [("prompt_holding_records", holder),
                    ("prompt_holding_nothing", {"session_id": "nobody", "prompt": "mirror quota"})]:
    for side in sides:
        hook(side, "UserPromptSubmit", event)
    samples = {side: [] for side in sides}
    for _ in range(HOOKS):
        for side in sides:
            samples[side].append(hook(side, "UserPromptSubmit", event)[0])
    counted = counts(lambda side: hook(side, "UserPromptSubmit", event, True))
    same[name] = counted["before"][1] == counted["after"][1]
    report(name, samples, {side: counted[side][2] for side in sides})
samples = {side: [] for side in sides}
for number in range(HOOKS):
    for side in sides:
        samples[side].append(start(side, f"new-{number}-{side}")[0])
turn = iter(range(100))
counted = counts(lambda side: start(side, f"counted-{side}-{next(turn)}", True))
same["session_start"] = counted["before"][1] == counted["after"][1]
report("session_start", samples, {side: counted[side][2] for side in sides})
print("RESULT identical_output", same)
if not all(same.values()):
    for side in sides:
        print(side, start(side, f"diff-{side}")[1])

