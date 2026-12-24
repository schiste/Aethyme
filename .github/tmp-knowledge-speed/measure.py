"""Temporary: hook and publish timings of two router builds on one fixture."""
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


def counts(call):
    """Fewest Git children of three calls a side: periodic work adds to one."""
    found = {}
    for _ in range(3):
        for side in sides:
            result = call(side)
            if side not in found or result[2] < found[side][2]:
                found[side] = result
    return found


def report(name, samples, children):
    for side in sides:
        values = sorted(samples[side])
        p95 = values[min(len(values) - 1, int(len(values) * 0.95))]
        print(f"RESULT {name} side={side} n={len(values)} median_ms={statistics.median(values):.1f} "
              f"p95_ms={p95:.1f} git_children={children[side]}")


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

# The publish fixture: 512 records quoting one file.
main, tree = f"{base}/main", f"{base}/tree"
write(f"{main}/docs/rules.md", "".join(f"Rule {n} keeps ledger {n}.\n" for n in range(1, 601)))
git(main, "init", "-q", "-b", "main")
git(main, "add", "-A")
git(main, "commit", "-qm", "note")
git(main, "worktree", "add", "-q", tree)
write(f"{tree}/.aethyme/knowledge/selection.json", json.dumps({"domain": "product", "documents": [
    {"slug": f"rule-{n}", "kind": "requirement", "title": "Ledger", "language": "en",
     "path": "docs/rules.md", "first": n, "last": n} for n in range(1, 513)]}))


def publish(side, *args, count=False):
    took, out, children = run(side, tree, ["knowledge", "publish", "--json", "--allow-write", *args],
                              grant, "", count, check=False)
    return took, json.loads(out), children


def commit():
    git(tree, "add", "-f", "docs", ".aethyme/knowledge")
    git(tree, "commit", "-qm", "step")


preview = publish("before")[1]
publish("before", "--confirm", preview["result"]["digest"])
commit()


def previews(name):
    times, children, replies = {side: [] for side in sides}, {}, {}
    for _ in range(PUBLISHES):
        for side in sides:
            times[side].append(publish(side)[0])
    for side in sides:
        _, replies[side], children[side] = publish(side, count=True)
    report(name, times, children)
    return replies


replies = previews("publish_unchanged_preview_512")
print("RESULT identical_status", replies["before"]["status"], replies["after"]["status"])
note = open(f"{tree}/docs/rules.md").read()
write(f"{tree}/docs/rules.md", "# Rules\n" + note)
commit()
replies = previews("publish_moved_preview_512")
print("RESULT identical_diff",
      replies["before"]["result"]["diff"] == replies["after"]["result"]["diff"],
      replies["before"]["result"]["moved"] == replies["after"]["result"]["moved"])
times, children = {side: [] for side in sides}, {}
for number in range(PUBLISHES + 1):
    for side in sides:
        digest = publish(side)[1]["result"]["digest"]
        took, reply, spawned = publish(side, "--confirm", digest, count=number == PUBLISHES)
        assert reply["result"]["preview"] is False, reply
        if number == PUBLISHES:
            children[side] = spawned
        else:
            times[side].append(took)
        git(tree, "checkout", "-q", "--", ".aethyme/knowledge")
        git(tree, "clean", "-qfd", ".aethyme/knowledge")
        with open(f"{tree}/.aethyme/knowledge/selection.json") as kept:
            assert kept.read()
report("publish_confirm_512", times, children)
