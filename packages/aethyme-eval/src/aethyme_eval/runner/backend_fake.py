"""A scripted agent for tests and rehearsals. Starts no process and calls no model.

A suite's `[fake]` table maps `"task/arm"`, a task name or `default` to
`{attempts = ["success", ...], files = {path = content}}`.
"""

from __future__ import annotations

from pathlib import Path

from .chau7 import Chau7Error
from .fake_logs import write_log

SCREENS = {
    "trust": "Do you trust the files in this folder?",
    "approval": "Do you want to proceed?",
    "launch_fail": "zsh: command not found: claude",
}


class FakeBackend:
    name = "fake"
    headless = False

    def __init__(self, script: dict, home: Path):
        self.script, self.home, self.closed, self.launched = script, Path(home), [], []

    def launch(self, spec: dict, record) -> None:
        trial = self.script.get(f"{spec['task']}/{spec['arm']}") or self.script.get(spec["task"])
        entry = trial or self.script.get("default", {})
        kinds = entry.get("attempts", ["success"])
        kind = kinds[min(spec["attempt"], len(kinds)) - 1]
        self.launched.append(spec["key"])
        record({"fake": kind, "tab_id": f"fake-{spec['key']}"})
        if kind == "success":
            for name, text in entry.get("files", {}).items():
                target = Path(spec["repo"]) / name
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_text(text, encoding="utf-8")
        if kind not in ("trust", "launch_fail", "lost"):
            write_log(spec, kind)

    def observe(self, spec: dict, handle: dict) -> dict:
        if handle["fake"] == "lost":
            raise Chau7Error("connection closed")
        if handle["fake"] == "slow":
            with (self.home / "claude" / "projects" / "fake" / f"{spec['session_id']}.jsonl").open(
                "a"
            ) as f:
                f.write("{}\n")
        return {"screen": SCREENS.get(handle["fake"], ""), "exited": False}

    def close(self, spec: dict, handle: dict) -> None:
        self.closed.append(handle["tab_id"])
