"""Deterministic, balanced workload selection for offline evaluation."""

from __future__ import annotations

import hashlib
import json
import random
from collections import defaultdict
from pathlib import Path
from typing import Any


def load_questions(path: Path) -> list[dict[str, Any]]:
    """Read and validate question records from a JSONL fixture."""
    rows = [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines() if line.strip()]
    ids = [row.get("id") for row in rows if isinstance(row, dict)]
    if len(ids) != len(rows) or any(not isinstance(item, str) or not item for item in ids):
        raise ValueError("every question requires a non-empty string id")
    if len(ids) != len(set(ids)):
        raise ValueError("question ids must be unique")
    if any(not isinstance(row.get("repo"), str) or not row["repo"] for row in rows):
        raise ValueError("every question requires a non-empty repo")
    return rows


def workload_sha256(rows: list[dict[str, Any]]) -> str:
    """Hash the selected prompt and answer data in canonical JSON form."""
    normalized = sorted(
        (
            {
                "id": row["id"],
                "repo": row["repo"],
                "question": row["question"],
                "answers": row["answers"],
            }
            for row in rows
        ),
        key=lambda item: item["id"],
    )
    payload = json.dumps(normalized, ensure_ascii=False, sort_keys=True, separators=(",", ":"), allow_nan=False)
    return hashlib.sha256(payload.encode("utf-8")).hexdigest()


def generate_workload(cases: list[dict[str, Any]], *, count: int, seed: int) -> dict[str, Any]:
    """Select a deterministic, round-robin sample across repositories."""
    if not isinstance(count, int) or isinstance(count, bool) or count < 1:
        raise ValueError("count must be a positive integer")
    if not isinstance(seed, int) or isinstance(seed, bool):
        raise ValueError("seed must be an integer")
    ids = [row.get("id") for row in cases if isinstance(row, dict)]
    if len(ids) != len(cases) or len(ids) != len(set(ids)):
        raise ValueError("cases must be JSON objects with unique ids")
    by_repo: dict[str, list[dict[str, Any]]] = defaultdict(list)
    for row in cases:
        if not isinstance(row.get("repo"), str) or not row["repo"] or not isinstance(row.get("question"), str):
            raise ValueError("every case requires repo and question")
        by_repo[row["repo"]].append(row)
    if count > len(cases):
        raise ValueError("count exceeds available cases")

    rng = random.Random(seed)
    repos = sorted(by_repo)
    for repo in repos:
        rng.shuffle(by_repo[repo])
    selected: list[dict[str, Any]] = []
    while len(selected) < count:
        for repo in repos:
            if by_repo[repo] and len(selected) < count:
                selected.append(by_repo[repo].pop())
    return {
        "schema_version": "aethyme-eval-workload-v1",
        "seed": seed,
        "requested_count": count,
        "selected_count": len(selected),
        "fixture_sha256": workload_sha256(selected),
        "cases": selected,
    }


def write_workload(path: Path, manifest: dict[str, Any]) -> None:
    """Write workload manifests atomically so a partial file is never accepted."""
    path.parent.mkdir(parents=True, exist_ok=True)
    partial = path.with_suffix(path.suffix + ".partial")
    partial.write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    partial.replace(path)
