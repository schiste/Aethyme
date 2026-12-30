"""Publish a mechanical knowledge catalogue in a scratch clone, never in a real repository."""

from __future__ import annotations

import hashlib
import json
import re
import shutil
import subprocess
from pathlib import Path

from .engines import Engine
from .pins import git
from .sections import MAX_DOCUMENTS, collect

BUILDER = 1  # bump when the selection rules change, to rebuild cached clones


def publish(engine: Engine, clone: Path, records: list[dict], *extra: str) -> tuple[bool, str]:
    """Write the selection and run ``knowledge publish``: a preview unless confirming."""
    documents = []
    for record in records:
        slug = "s" + hashlib.sha256(f"{record['path']}:{record['first']}".encode()).hexdigest()[:16]
        documents.append(dict(record, slug=slug, language="en"))
    selection = clone / ".aethyme" / "knowledge" / "selection.json"
    selection.parent.mkdir(parents=True, exist_ok=True)
    selection.write_text(json.dumps({"domain": "product", "documents": documents}), encoding="utf-8")
    env = dict(engine.env, AETHYME_KNOWLEDGE_K6="1", AETHYME_KNOWLEDGE_K2="1")
    command = [str(engine.router), "knowledge", "publish", "--allow-write", *extra]
    done = subprocess.run(command, cwd=clone, env=env, capture_output=True, text=True, check=False)
    return not done.returncode, done.stdout + done.stderr


def accepted(engine: Engine, clone: Path, records: list[dict]) -> list[dict]:
    """Drop what publishing refuses, found by the refusal's location or by halving."""
    if not records:
        return []
    ok, output = publish(engine, clone, records)
    if ok:
        return records
    if len(records) == 1:
        return []
    named = re.search(r"passage (.+?):(\d+)-(\d+)", output)
    if named:
        rest = [r for r in records if (r["path"], r["first"]) != (named[1], int(named[2]))]
        if len(rest) < len(records):
            return accepted(engine, clone, rest)
    half = len(records) // 2
    return accepted(engine, clone, records[:half]) + accepted(engine, clone, records[half:])


def build(publisher: Engine, pinned: Path, work: Path) -> list[dict]:
    """A committed catalogue in ``work/brief/<repo>``; returns its records."""
    clone = work / "brief" / pinned.name
    marker = work / "brief" / f"{pinned.name}.json"
    head = git(pinned, "rev-parse", "HEAD").stdout.strip()
    version = subprocess.check_output([str(publisher.router), "--version"], text=True)
    stamp = [BUILDER, head, version]
    if marker.is_file() and clone.is_dir():
        saved = json.loads(marker.read_text(encoding="utf-8"))
        if saved["stamp"] == stamp:
            return saved["records"]
    shutil.rmtree(clone, ignore_errors=True)
    clone.parent.mkdir(parents=True, exist_ok=True)
    git(clone.parent, "clone", "-q", "--shared", "--no-checkout", str(pinned.resolve()), clone.name)
    git(clone, "checkout", "-q", "--detach", head)
    # The repository's own notes would mix with the mechanical ones.
    shutil.rmtree(clone / ".aethyme" / "knowledge", ignore_errors=True)
    records, refused, pool = [], 0, collect(clone)
    while pool and len(records) < MAX_DOCUMENTS:
        batch, pool = pool[: MAX_DOCUMENTS - len(records)], pool[MAX_DOCUMENTS - len(records) :]
        kept = accepted(publisher, clone, records + batch)
        refused += len(records) + len(batch) - len(kept)
        records = kept
    if records:
        ok, output = publish(publisher, clone, records)
        digest = re.search(r"Digest: (\w+)", output)
        if not ok or not digest or not publish(publisher, clone, records, "--confirm", digest[1])[0]:
            raise SystemExit(f"{pinned.name}: publishing failed: {output[-600:]}")
        git(clone, "add", "-f", ".aethyme/knowledge")
        identity = ["-c", "user.name=scorecard", "-c", "user.email=scorecard@localhost"]
        git(clone, *identity, "commit", "-q", "--no-verify", "-m", "mechanical catalogue")
    print(f"{pinned.name}: catalogue of {len(records)} records, {refused} refused", flush=True)
    marker.write_text(json.dumps({"stamp": stamp, "records": records}), encoding="utf-8")
    return records
