"""Pin exact inputs outside the candidate's checkout before a development run."""

import hashlib
import json
import subprocess
import sys
from pathlib import Path


def digest(path):
    with Path(path).open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def identity(repo, files):
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=repo, timeout=15, text=True).strip()

    if git("status", "--porcelain", "--untracked-files=all"):
        raise ValueError("dirty evaluation checkout")
    head = git("rev-parse", "HEAD")
    manifest = json.loads(files["manifest"].read_bytes())
    if (
        head != manifest["git_head"]
        or digest(repo / ".aethyme/knowledge/manifest.json") != manifest["revision"]
    ):
        raise ValueError("checkout or knowledge pin mismatch")
    with files["profile"].open() as source:
        profile = json.load(source)
    required = {"cpu_ms", "rss_bytes", "wall_ms", "disk_bytes", "io_bytes"}
    if set(profile) != required or not all(type(v) is int and v > 0 for v in profile.values()):
        raise ValueError("invalid resource profile")
    return {
        "schema": "aethyme-replay-pins/v1",
        "scope": "development",
        "git_head": head,
        "knowledge_revision": manifest["revision"],
        "profile": profile,
        "sha256": {key: digest(path) for key, path in files.items()},
    }


def artifact(path, obj):
    with path.open("x", encoding="utf-8") as f:
        f.write(json.dumps(obj, allow_nan=False, sort_keys=True, indent=2) + "\n")
    return digest(path)


def resources(before, after, wall_ms, disk):
    return {
        "wall_ms": wall_ms,
        "disk_bytes": disk,
        "rss_bytes": max(r.ru_maxrss for r in after) * (1 if sys.platform == "darwin" else 1024),
        "cpu_ms": 1000
        * sum(
            (b.ru_utime + b.ru_stime) - (a.ru_utime + a.ru_stime)
            for a, b in zip(before, after, strict=True)
        ),
        "io_bytes": 512
        * sum(
            b.ru_inblock + b.ru_oublock - a.ru_inblock - a.ru_oublock
            for a, b in zip(before, after, strict=True)
        ),
    }
