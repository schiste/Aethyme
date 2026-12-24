"""Temporary: publish of 512 records quoting one file, both builds."""
import json

from common import PUBLISHES, base, git, grant, run, sides, write
from report import report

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
