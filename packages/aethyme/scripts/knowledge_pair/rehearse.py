"""Exercise install.sh offline on trusted dev pairs inside disposable session scratch."""
import argparse
import fcntl
import json
import os
import platform
import re
import shutil
import tempfile
from pathlib import Path

from pair_fixture import NAMES, TARGETS, digest, pair, release, require
from pair_process import coverage, runner, verify


def rehearse(root, args, data, report):
    repo, home, dest = root / "R9-Playground", root / "home", root / "installed"
    for path in (repo, home, dest):
        path.mkdir()
    env = dict(HOME=str(home), TMPDIR=str(root), LANG="C", GIT_CONFIG_GLOBAL="/dev/null",
               GIT_CONFIG_NOSYSTEM="1", GIT_TERMINAL_PROMPT="0", RAYON_NUM_THREADS="1",
               PATH=f"{dest}:/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin:/usr/local/bin",
               AETHYME_AUTO_UPDATE="off", AETHYME_UPDATE_CHECK="off")
    for key in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "AETHYME_HOST_CACHE_DIR",
                "AETHYME_HOST_STATE_DIR", "AETHYME_WORKTREE_ROOT"):
        (home / key).mkdir()
        env[key] = str(home / key)

    call = runner(repo, env, report)

    call("init", ["git", "init", "--quiet", "--template="])
    (repo / "work.txt").write_text("authored\n")
    call("stage", ["git", "add", "work.txt"])
    git = ["git", "-c", "user.name=Playground", "-c", "user.email=fixture@example.invalid"]
    call("commit", git + ["commit", "--quiet", "-m", "fixture"])
    (repo / "work.txt").write_text("pending edit\n")
    (repo / "unknown").write_text("untracked\n")
    (dest / "unmanaged").write_text("preserve\n")
    old, new = data["baseline_sha256"], data["binary_sha256"]
    require(all(old[n] != new[n] for n in NAMES), "need distinct builds of both executables")
    managed = dest / ".aethyme-managed"
    version = data["version"]
    manifests = {}
    archives = {}
    for side, expected in (("baseline", old), ("bin", new)):
        manifests[side], archives[side] = release(root / side, args.archive / side, expected,
                                                  version, data["target"], args.installer, data["base"])

    def install(label, side, refusal=None):
        call(label, ["/bin/sh", args.installer, "--no-verify-signature", "--install-dir", dest,
                     "--version", version], {"AETHYME_RELEASE_BASE_URL": (root / side).as_uri()},
             refusal=refusal)

    install("fresh", "baseline")
    first = verify(call, dest, managed, manifests, version, "baseline", old)
    router = dest / NAMES[0]
    request = [router, "knowledge", "request"]
    flags = {"AETHYME_KNOWLEDGE_K6": "1", "AETHYME_KNOWLEDGE_M0": "1"}
    cap = '{"schema_version":1,"operation":"capabilities"}\n'
    call("disabled", request, stdin=cap, refusal="unavailable")
    enrolled = json.loads(call("enroll", [router, "knowledge", "enroll", "--allow-write",
                                          "playground", "notes"], {**flags, "AETHYME_KNOWLEDGE_K2": "1"}))
    require(enrolled["ok"] and enrolled["result"]["visibility"] == "private"
            and len(enrolled["result"]["ids"]) == 2, "private enrollment")
    (repo / "evidence.json").write_text(json.dumps(enrolled))
    evidence = ["work.txt", "unknown", "evidence.json", ".git/HEAD", ".git/index"]
    authored = sorted(p for p in (repo / ".aethyme/knowledge").rglob("*") if p.is_file())
    inventory = {p: digest(p) for p in [repo / n for n in evidence] + authored + [dest / "unmanaged"]}
    report["authored_files"] = len(authored)

    def check(label):
        require(all(p.is_file() and digest(p) == h for p, h in inventory.items()), "inventory changed")
        reply = json.loads(call(label, request, flags, cap))
        require(reply["ok"] and reply["revision"] == enrolled["revision"], "revision changed")
        report["coverage"].append(coverage(reply))

    check("baseline_read")
    # Model a single bit of archive damage, preserving the original trusted manifest.
    with archives["bin"].open("r+b") as f:
        byte = f.read(1)
        f.seek(0)
        f.write(bytes([byte[0] ^ 1]))
        f.flush()
        install("damaged_archive", "bin", "SHA-256 mismatch")
        f.seek(0)
        f.write(byte)
    require(verify(call, dest, managed, manifests, version, "baseline", old) == first, "damage changed baseline")
    check("damage_read")
    with (managed / ".update.lock").open("r+b") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        install("busy_writer", "bin", "another update holds")
    require(verify(call, dest, managed, manifests, version, "baseline", old) == first, "busy writer changed baseline")
    check("busy_read")
    install("replace", "bin")
    second = verify(call, dest, managed, manifests, version, "bin", new)
    require(second != first and (managed / "previous").resolve() == first and pair(first) == old,
            "missing rollback bundle")
    check("candidate_read")
    install("rollback", "baseline")
    require(verify(call, dest, managed, manifests, version, "baseline", old) == first and (managed / "previous").resolve() == second
            and pair(second) == new, "rollback selector")
    check("restored_read")
    call("disabled_after", request, stdin=cap, refusal="unavailable")
    require(len(report["coverage"]) == 5, "missing capability samples")
    report["verified"] = True


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", required=True, type=Path)
    parser.add_argument("--metadata-sha256", required=True)
    parser.add_argument("--installer", required=True, type=Path)
    args = parser.parse_args()
    args.archive = args.archive.resolve(strict=True)
    args.installer = args.installer.resolve(strict=True)
    scratch = Path(os.environ["AETHYME_SESSION_SCRATCH_DIR"]).resolve(strict=True)
    require(scratch.is_dir() and scratch.parent.name == ".aethyme-session-scratch",
            "expected broker session scratch")
    metadata = args.archive / "candidate.json"
    require(digest(metadata) == args.metadata_sha256, "unreviewed candidate metadata")
    data = json.loads(metadata.read_text())
    require(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", data["version"])
            and data["target"] in TARGETS and platform.system() in ("Darwin", "Linux"), "target")
    required = 8 * sum((args.archive / side / n).stat().st_size
                       for n in NAMES for side in ("bin", "baseline"))
    require(shutil.disk_usage(scratch).free >= required, "insufficient scratch headroom")
    report = dict(schema="aethyme.pair-rehearsal/v1", version=data["version"],
                  metadata_sha256=args.metadata_sha256, installer_sha256=digest(args.installer),
                  target=data["target"], same_version=True, signed=False, activation_allowed=False,
                  verified=False, steps=[], coverage=[], disk_peak_bytes=None)
    try:
        with tempfile.TemporaryDirectory(dir=scratch, prefix="pair-") as directory:
            rehearse(Path(directory), args, data, report)
    finally:
        print(json.dumps(report, sort_keys=True))


if __name__ == "__main__":
    main()
