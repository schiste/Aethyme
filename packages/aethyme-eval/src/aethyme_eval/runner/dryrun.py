"""Show trials, limits and the exact commands, and start nothing."""

from __future__ import annotations

from pathlib import Path

from .command import agent_argv, shell_line
from .fixture import values_for


def command_line(provider, arm, backend: str) -> str:
    env = {**provider.env, **arm.env}
    argv = agent_argv(provider, "<session-id>", headless=backend == "headless")
    line = shell_line(
        {
            "argv": argv,
            "env": dict.fromkeys(env, "<value>"),
            "path": "",
            "prompt_file": "<prompt-file>",
        }
    )
    return line if backend != "fake" else f"(scripted) {line}"


def describe(suite, trials: list, slots: list, backend: str) -> str:
    limits = suite.limits
    lines = [
        f"suite {suite.name}: {len(trials)} trials on backend {backend}, nothing launched",
        f"limits: {limits or 'NONE: a real run would be refused'}",
        "slots: " + ", ".join(f"{arm or 'any arm'}: {path}" for arm, path in slots),
    ]
    for trial in trials:
        arm, task = suite.arms[trial["arm"]], suite.tasks[trial["task"]]
        lines.append(f"  {trial['id']} (starts in {arm.start or suite.start})")
        slot = next((path for name, path in slots if name in (None, trial["arm"])), "<slot>")
        values = values_for(suite, arm, trial, Path(slot), Path("<attempt>")) | {"repo": "<repo>"}
        for label, command in [
            *[("setup", c) for c in (*arm.setup, task.plan) if c],
            *[("service", c) for c in arm.service],
            *[("score", c) for c in (*arm.after, task.score) if c],
        ]:
            lines.append(f"      {label}: " + " ".join(p.format(**values) for p in command))
        for name in task.slots.values() if task.slots else [trial["provider"]]:
            lines.append(f"      {command_line(suite.providers[name], arm, backend)}")
    return "\n".join(lines)
