"""Rotate only this evaluator's private, uniquely named diagnostic segments."""

import argparse
import json
import os
import re
import stat
import time
import uuid
from pathlib import Path

PATTERN = re.compile(r"(trace|aggregate)-[0-9a-f]{32}\.jsonl")
DAY = 86400


def owned(root):
    root = Path(root)
    if (
        root.is_symlink()
        or not root.is_dir()
        or root.stat().st_uid != os.getuid()
        or root.stat().st_mode & 0o077
    ):
        raise ValueError("private operator directory required")
    files = []
    for p in root.iterdir():
        if PATTERN.fullmatch(p.name):
            st = p.lstat()
            if (
                not stat.S_ISREG(st.st_mode)
                or st.st_nlink != 1
                or st.st_uid != os.getuid()
                or st.st_mode & 0o077
            ):
                raise ValueError("invalid private segment")
            files.append((p, st))
    return files


def rotate(root, apply=False, now=None):
    now = time.time() if now is None else now
    total = expired = freed = 0
    for p, st in owned(root):
        age = 7 if p.name.startswith("trace-") else 90
        total += st.st_size
        if now - st.st_mtime >= age * DAY:
            expired += 1
            if apply:
                if p.lstat() != st:
                    raise ValueError("concurrent segment change")
                p.unlink()
                freed += st.st_size
    return {"segments_expired": expired, "bytes_removed": freed, "bytes_remaining": total - freed}


def store(root, kind, raw, limit):
    if kind not in ("trace", "aggregate") or not raw or len(raw) > limit or limit <= 0:
        raise ValueError("invalid segment")
    if any(not isinstance(json.loads(line), dict) for line in raw.splitlines()):
        raise ValueError("expected JSON objects")
    import fcntl

    # Serialize writers in a private directory. Never prune active command logs.
    handle = os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fcntl.flock(handle, fcntl.LOCK_EX)
        result = rotate(root, True)
        if result["bytes_remaining"] + len(raw) > limit:
            raise ValueError("retention budget reached")
        dest = Path(root) / (kind + "-" + uuid.uuid4().hex + ".jsonl")
        with os.fdopen(os.open(dest, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "wb") as target:
            target.write(raw)
        return dest
    finally:
        os.close(handle)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--prune", action="store_true")
    parser.add_argument("--store", choices=["trace", "aggregate"])
    parser.add_argument("--max-bytes", type=int, default=64 * 1024 * 1024)
    args = parser.parse_args()
    if not 0 < args.max_bytes <= 1024**3:
        parser.error("invalid size limit")
    if args.store:
        import sys

        store(args.directory, args.store, sys.stdin.buffer.read(args.max_bytes + 1), args.max_bytes)
    print(json.dumps(rotate(args.directory, args.prune)))


if __name__ == "__main__":
    main()
