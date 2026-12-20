"""Collect blinded, read-only Aethyme knowledge search responses for frozen tasks."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import subprocess
from pathlib import Path
from typing import Any


def request(binary: Path, repo: Path, payload: dict[str, Any]) -> dict[str, Any]:
    env = {
        k: v
        for k, v in os.environ.items()
        if not k.startswith(("AETHYME_KNOWLEDGE_", "CHAU7_EXPERIMENT_"))
    }
    env.update({"AETHYME_KNOWLEDGE_K4": "1", "AETHYME_KNOWLEDGE_K6": "1"})
    proc = subprocess.run(
        [str(binary), "knowledge", "request"],
        cwd=repo,
        input=json.dumps(payload) + "\n",
        text=True,
        capture_output=True,
        check=True,
        timeout=20,
        env=env,
    )
    response = json.loads(proc.stdout)
    if response.get("status") not in {"ok", "partial"} or not isinstance(
        response.get("result"), dict
    ):
        raise ValueError(f"knowledge request failed: {response.get('status')}")
    if payload.get("revision") and response.get("revision") != payload["revision"]:
        raise ValueError("knowledge response revision differs from requested pin")
    return response


def collect(manifest: dict[str, Any], binary: Path, repo: Path) -> dict[str, Any]:
    if not isinstance(manifest, dict) or set(manifest) != {
        "schema_version",
        "git_head",
        "revision",
        "tasks",
    }:
        raise ValueError(
            "manifest must contain exactly schema_version, git_head, revision, and tasks"
        )
    if (
        manifest.get("schema_version") != 1
        or not isinstance(manifest.get("tasks"), list)
        or not manifest["tasks"]
    ):
        raise ValueError("unsupported collector manifest")
    if any(
        not isinstance(manifest[key], str) or not manifest[key].strip()
        for key in ("git_head", "revision")
    ):
        raise ValueError("manifest Git HEAD and revision pins must be non-empty strings")
    ids: set[str] = set()
    questions: set[str] = set()
    results: dict[str, Any] = {}
    for task in manifest["tasks"]:
        if not isinstance(task, dict) or set(task) != {"id", "question"}:
            raise ValueError("collector tasks must contain only id and question (no labels)")
        ident, question = task["id"], task["question"]
        if (
            not isinstance(ident, str)
            or not ident
            or not isinstance(question, str)
            or not question.strip()
        ):
            raise ValueError("task id and question must be non-empty strings")
        normalized = " ".join(question.split()).casefold()
        if ident in ids or normalized in questions:
            raise ValueError("duplicate task id or question")
        ids.add(ident)
        questions.add(normalized)
    git_head = subprocess.run(
        ["git", "rev-parse", "HEAD"],
        cwd=repo,
        text=True,
        capture_output=True,
        check=True,
        timeout=10,
    ).stdout.strip()
    if git_head != manifest.get("git_head"):
        raise ValueError("Playground Git HEAD differs from frozen manifest")
    with binary.open("rb") as source:
        binary_digest = hashlib.file_digest(source, "sha256").hexdigest()
    caps = request(binary, repo, {"schema_version": 1, "operation": "capabilities"})
    revision = caps.get("revision")
    if revision != manifest.get("revision"):
        raise ValueError("knowledge revision differs from frozen manifest")
    for task in manifest["tasks"]:
        ident, question = task["id"], task["question"]
        response = request(
            binary,
            repo,
            {
                "schema_version": 1,
                "operation": "search",
                "request": question,
                "limit": 10,
                "revision": revision,
            },
        )
        citations = response["result"].get("citations")
        if not isinstance(citations, list) or any(
            not isinstance(c, dict) or not {"id", "path", "start_line", "end_line"} <= set(c)
            for c in citations
        ):
            raise ValueError(f"malformed citations for task {ident}")
        ranked = list(dict.fromkeys(c["path"] for c in citations))
        results[ident] = {
            "revision": revision,
            "status": response["status"],
            "ranked": ranked,
            "citations": citations,
        }
    with binary.open("rb") as source:
        if hashlib.file_digest(source, "sha256").hexdigest() != binary_digest:
            raise ValueError("measured executable changed")
    if (
        subprocess.run(
            ["git", "rev-parse", "HEAD"],
            cwd=repo,
            text=True,
            capture_output=True,
            check=True,
            timeout=10,
        ).stdout.strip()
        != git_head
    ):
        raise ValueError("Playground revision changed")
    encoded = json.dumps(
        manifest, ensure_ascii=False, sort_keys=True, separators=(",", ":")
    ).encode()
    return {
        "schema_version": 1,
        "split": "heldout",
        "git_head": git_head,
        "revision": revision,
        "manifest_sha256": hashlib.sha256(encoded).hexdigest(),
        "binary_sha256": binary_digest,
        "results": results,
    }


def validate_pair(baseline: dict[str, Any], candidate: dict[str, Any]) -> None:
    """Require both arms to have been collected from the same frozen manifest and Playground head."""
    pins = ("schema_version", "split", "git_head", "revision", "manifest_sha256")
    if any(baseline.get(key) != candidate.get(key) for key in pins):
        raise ValueError("paired runs do not share manifest, Git HEAD, revision, and split pins")
    if not isinstance(baseline.get("results"), dict) or set(baseline["results"]) != set(
        candidate.get("results", {})
    ):
        raise ValueError("paired runs must contain the same task ids")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--repo", type=Path, required=True)
    parser.add_argument("--output", required=True, help="JSON output path, or - for stdout")
    args = parser.parse_args()
    output = collect(
        json.loads(args.manifest.read_text()), args.binary.resolve(), args.repo.resolve()
    )
    rendered = json.dumps(output, indent=2, sort_keys=True) + "\n"
    if args.output == "-":
        print(rendered, end="")
    else:
        with Path(args.output).open("x") as stream:
            stream.write(rendered)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
