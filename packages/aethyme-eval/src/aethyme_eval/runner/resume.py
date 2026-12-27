"""Bind a run to launch overrides and the files directly used to prepare and score it."""

from __future__ import annotations

import hashlib
import json
from pathlib import Path

from .model import SuiteError


def contents(path: Path, parents: tuple = ()):
    """Mirror fixture copying, including executable bits and excluding Python caches."""
    if path.is_dir():
        directory = path.resolve()
        if directory in parents:
            raise SuiteError(f"recursive fixture directory: {path}")
        return {
            child.name: contents(child, (*parents, directory))
            for child in sorted(path.iterdir())
            if child.name != "__pycache__" and not child.name.endswith(".pyc")
        }
    if not path.is_file():
        raise SuiteError(f"expected a regular launch input: {path}")
    with path.open("rb") as stream:
        return (path.stat().st_mode & 0o111, hashlib.file_digest(stream, "sha256").hexdigest())


def referenced_files(suite, selected):
    """Include explicit command inputs, leaving slot-generated outputs to each attempt."""
    files, commands = set(), []
    for task in suite.tasks.values():
        files.update(path for path in (task.fixture, task.check) if path)
        commands.extend((task.plan, task.score))
    for name in selected:
        arm = suite.arms[name]
        if arm.aethyme:
            files.add(Path(arm.aethyme).expanduser())
        commands.extend((*arm.setup, *arm.service, *arm.after))
    base = suite.path.parent
    for command in commands:
        for arg in command:
            # Never interpret shell fragments, output placeholders or options as filenames.
            if arg.startswith("-") or not (
                arg.startswith("{suite_dir}/") or arg.endswith((".py", ".sh"))
            ):
                continue
            path = base / arg.replace("{suite_dir}", str(base))
            if path.is_file():
                files.add(path)
    return {str(path): contents(path) for path in sorted(files)}


def bind_launch(state, suite, slots, backend):
    """Persist only a digest, never the text of an override or launch input."""
    selected = {trial["arm"] for trial in state["trials"]}
    try:
        effective = {
            "suite": str(suite.path),
            "start": suite.start,
            "providers": {name: provider.args for name, provider in suite.providers.items()},
            "slots": [(arm, str(Path(path).resolve())) for arm, path in slots],
            "endpoint": backend.endpoint[0] if backend.name == "chau7" else None,
            "prompts": {name: task.prompt for name, task in suite.tasks.items()},
            "files": referenced_files(suite, selected),
        }
    except OSError as error:
        raise SuiteError(f"cannot read evaluation inputs: {error}") from error
    signature = hashlib.sha256(json.dumps(effective, sort_keys=True).encode()).hexdigest()
    if "launch_digest" in state or any(trial["attempts"] for trial in state["trials"]):
        if signature != state.get("launch_digest"):
            raise SuiteError("launch settings or inputs changed or are unknown, use a new --run-dir")
    state["launch_digest"] = signature
