import os
import subprocess
import sys
import textwrap

import pytest

from scripts.collect_retrieval import PersistentRequest, collect

SERVER = """
import json
import os
import sys
import time

calls = 0
for line in sys.stdin:
    frame = json.loads(line)
    if "id" not in frame:
        continue
    ident = frame["id"]
    if frame["method"] == "initialize":
        result = {"protocolVersion": "2025-06-18"}
    else:
        calls += 1
        args = frame["params"]["arguments"]
        if args["operation"] == "search":
            assert calls > 1, "process was not reused"
        if args.get("request") == "timeout":
            time.sleep(10)
        if args.get("request") == "oversize":
            sys.stdout.write("x" * (9 * 1024 * 1024))
            sys.stdout.flush()
            continue
        if args.get("request") == "eof":
            sys.exit(0)
        if args.get("request") == "wrong-id":
            ident += 1
        body = {"schema_version": 1 if args.get("request") != "wrong-schema" else 2,
                "ok": True, "status": "ok",
                "revision": "b" * 64 if args.get("request") != "wrong-revision" else "stale",
                "result": {"citations": [{"id": str(calls), "path": "src/config.rs",
                                           "start_line": 1, "end_line": 2}]}}
        result = {"isError": False, "content": [{"type": "text", "text": json.dumps(body)}]}
    print(json.dumps({"jsonrpc": "2.0", "id": ident, "result": result}), flush=True)
"""


@pytest.fixture
def binary(tmp_path, monkeypatch):
    script = tmp_path / "fake_server.py"
    script.write_text(textwrap.dedent(SERVER))
    original = subprocess.Popen

    def launch(argv, *args, **kwargs):
        if argv[1:] == ["knowledge", "mcp"]:
            assert kwargs["stderr"] == subprocess.DEVNULL
            assert kwargs["env"]["AETHYME_KNOWLEDGE_K6"] == "1"
            return original([sys.executable, "-B", str(script)], *args, **kwargs)
        return original(argv, *args, **kwargs)

    monkeypatch.setattr("scripts.collect_retrieval.subprocess.Popen", launch)
    return script


def test_collect_reuses_one_child_and_preserves_output(binary, tmp_path):
    subprocess.run(["git", "init", "-q"], cwd=tmp_path, check=True)
    env = os.environ | {
        "GIT_AUTHOR_NAME": "Test",
        "GIT_AUTHOR_EMAIL": "test@example.com",
        "GIT_COMMITTER_NAME": "Test",
        "GIT_COMMITTER_EMAIL": "test@example.com",
    }
    subprocess.run(
        ["git", "commit", "-q", "--allow-empty", "-m", "fixture"], cwd=tmp_path, check=True, env=env
    )
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=tmp_path, text=True).strip()
    manifest = {
        "schema_version": 1,
        "git_head": head,
        "revision": "b" * 64,
        "tasks": [{"id": "one", "question": "first"}, {"id": "two", "question": "second"}],
    }
    report = collect(manifest, binary, tmp_path, persistent=True)
    assert report["results"]["one"]["ranked"] == ["src/config.rs"]
    assert report["results"]["one"]["citations"][0]["id"] == "2"
    assert report["results"]["two"]["citations"][0]["id"] == "3"


@pytest.mark.parametrize(
    "question,error,match",
    [
        ("timeout", TimeoutError, "timed out"),
        ("oversize", ValueError, "line limit"),
        ("eof", ValueError, "closed its output"),
        ("wrong-id", ValueError, "envelope"),
        ("wrong-schema", ValueError, "schema"),
        ("wrong-revision", ValueError, "revision"),
        ("x" * 65536, ValueError, "request exceeds line limit"),
    ],
    ids=["timeout", "oversize", "eof", "id", "schema", "revision", "request-size"],
)
def test_error_closes_child(binary, tmp_path, question, error, match):
    transport = PersistentRequest(binary, tmp_path, timeout=1)
    with pytest.raises(error, match=match), transport as fetch:
        fetch({"schema_version": 1, "operation": "capabilities"})
        fetch(
            {"schema_version": 1, "operation": "search", "request": question, "revision": "b" * 64}
        )
    assert transport.proc.poll() is not None
