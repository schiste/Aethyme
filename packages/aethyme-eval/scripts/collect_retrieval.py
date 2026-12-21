"""Collect blinded, read-only Aethyme knowledge search responses for frozen tasks."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import select
import subprocess
import time
from contextlib import nullcontext
from functools import partial
from pathlib import Path
from typing import Any


def request_env() -> dict[str, str]:
    env = {
        k: v
        for k, v in os.environ.items()
        if not k.startswith(("AETHYME_KNOWLEDGE_", "CHAU7_EXPERIMENT_"))
    }
    env.update({"AETHYME_KNOWLEDGE_K4": "1", "AETHYME_KNOWLEDGE_K6": "1"})
    return env


def request(binary: Path, repo: Path, payload: dict[str, Any]) -> dict[str, Any]:
    proc = subprocess.run(
        [str(binary), "knowledge", "request"],
        cwd=repo,
        input=json.dumps(payload) + "\n",
        text=True,
        capture_output=True,
        check=True,
        timeout=20,
        env=request_env(),
    )
    response = json.loads(proc.stdout)
    if response.get("status") not in {"ok", "partial"} or not isinstance(
        response.get("result"), dict
    ):
        raise ValueError(f"knowledge request failed: {response.get('status')}")
    if payload.get("revision") and response.get("revision") != payload["revision"]:
        raise ValueError("knowledge response revision differs from requested pin")
    return response


class PersistentRequest:
    """Sequential, bounded JSON-RPC requests to the local read-only service."""

    def __init__(self, binary: Path, repo: Path, timeout: float = 20):
        self.binary = binary
        self.repo = repo
        self.timeout = timeout
        self.sequence = 0

    def __enter__(self):
        self.proc = subprocess.Popen(
            [str(self.binary), "knowledge", "mcp"],
            cwd=self.repo,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            env=request_env(),
            bufsize=0,
        )
        try:
            self.input_fd = self.proc.stdin.fileno()
            self.output_fd = self.proc.stdout.fileno()
            os.set_blocking(self.input_fd, False)
            os.set_blocking(self.output_fd, False)
            reply = self.exchange(
                "initialize",
                {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {"name": "aethyme-eval", "version": "1"},
                },
            )
            if reply.get("protocolVersion") != "2025-06-18":
                raise ValueError("unsupported knowledge MCP protocol")
            self.send(
                {"jsonrpc": "2.0", "method": "notifications/initialized"},
                time.monotonic() + self.timeout,
            )
        except BaseException:
            self.__exit__(None, None, None)
            raise
        return self

    def __exit__(self, *_):
        self.proc.stdin.close()
        self.proc.stdout.close()
        try:
            self.proc.wait(timeout=1)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait(timeout=2)

    def send(self, frame, deadline):
        data = json.dumps(frame).encode() + b"\n"
        if len(data) > 65536:
            raise ValueError("knowledge MCP request exceeds line limit")
        view = memoryview(data)
        while view:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not select.select([], [self.input_fd], [], remaining)[1]:
                raise TimeoutError("knowledge MCP request timed out")
            try:
                view = view[os.write(self.input_fd, view) :]
            except BlockingIOError:
                continue
            except BrokenPipeError:
                raise ValueError("knowledge MCP child closed its input") from None

    def exchange(self, method, params):
        self.sequence += 1
        deadline = time.monotonic() + self.timeout
        self.send(
            {"jsonrpc": "2.0", "id": self.sequence, "method": method, "params": params}, deadline
        )
        data = bytearray()
        max_line = 8 * 1024 * 1024
        while b"\n" not in data:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not select.select([self.output_fd], [], [], remaining)[0]:
                raise TimeoutError("knowledge MCP response timed out")
            try:
                chunk = os.read(self.output_fd, min(65536, max_line + 1 - len(data)))
            except BlockingIOError:
                continue
            if not chunk:
                raise ValueError("knowledge MCP child closed its output")
            data.extend(chunk)
            if len(data) > max_line:
                raise ValueError("knowledge MCP response exceeds line limit")
        if data.count(b"\n") != 1 or not data.endswith(b"\n"):
            raise ValueError("unexpected knowledge MCP output")
        try:
            reply = json.loads(data)
        except (ValueError, RecursionError):
            raise ValueError("invalid knowledge MCP response JSON") from None
        if (
            not isinstance(reply, dict)
            or reply.get("jsonrpc") != "2.0"
            or type(reply.get("id")) is not int
            or reply["id"] != self.sequence
            or "error" in reply
            or not isinstance(reply.get("result"), dict)
        ):
            raise ValueError("invalid knowledge MCP response envelope")
        return reply["result"]

    def __call__(self, payload):
        if payload.get("operation") not in {"capabilities", "search"}:
            raise ValueError("unsupported collector operation")
        reply = self.exchange("tools/call", {"name": "knowledge", "arguments": payload})
        content = reply.get("content")
        if (
            reply.get("isError") is not False
            or not isinstance(content, list)
            or len(content) != 1
            or not isinstance(content[0], dict)
            or content[0].get("type") != "text"
            or not isinstance(content[0].get("text"), str)
        ):
            raise ValueError("invalid knowledge MCP tool response")
        try:
            response = json.loads(content[0]["text"])
        except (ValueError, RecursionError):
            raise ValueError("invalid knowledge MCP tool JSON") from None
        if (
            not isinstance(response, dict)
            or type(response.get("schema_version")) is not int
            or response["schema_version"] != 1
            or response.get("ok") is not True
            or response.get("status") not in ("ok", "partial")
            or not isinstance(response.get("result"), dict)
            or not isinstance(response.get("revision"), str)
            or not response["revision"]
        ):
            raise ValueError("invalid knowledge MCP result schema")
        if payload.get("revision") and response["revision"] != payload["revision"]:
            raise ValueError("knowledge response revision differs from requested pin")
        return response


def collect(
    manifest: dict[str, Any], binary: Path, repo: Path, *, persistent: bool = False
) -> dict[str, Any]:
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
    transport = (
        PersistentRequest(binary, repo)
        if persistent
        else nullcontext(partial(request, binary, repo))
    )
    with transport as fetch:
        caps = fetch({"schema_version": 1, "operation": "capabilities"})
        revision = caps.get("revision")
        if revision != manifest.get("revision"):
            raise ValueError("knowledge revision differs from frozen manifest")
        for task in manifest["tasks"]:
            ident, question = task["id"], task["question"]
            response = fetch(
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
    parser.add_argument(
        "--persistent", action="store_true", help="reuse a read-only stdio MCP child"
    )
    args = parser.parse_args()
    output = collect(
        json.loads(args.manifest.read_text()),
        args.binary.resolve(),
        args.repo.resolve(),
        persistent=args.persistent,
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
