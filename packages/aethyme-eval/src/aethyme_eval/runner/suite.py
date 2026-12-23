"""Load a suite file (TOML) and refuse what cannot be run."""

from __future__ import annotations

import hashlib
import shlex
import tomllib
from dataclasses import fields, replace
from pathlib import Path

from .model import Arm, Limits, Provider, Suite, SuiteError, Task


def build(kind, table: dict, where: str, **extra):
    """One dataclass from one TOML table; unknown keys are mistakes, not noise."""
    known = {item.name for item in fields(kind)}
    unknown = set(table) - known
    if unknown:
        raise SuiteError(f"{where}: unknown keys {sorted(unknown)}")
    values = {k: tuple(v) if isinstance(v, list) else v for k, v in table.items()}
    try:
        return kind(**{**values, **extra})
    except TypeError as error:
        raise SuiteError(f"{where}: {error}") from error


def load_task(name: str, table: dict, base: Path) -> Task:
    table = dict(table)
    prompt = table.pop("prompt", "")
    if "prompt_file" in table:
        prompt = (base / table.pop("prompt_file")).read_text(encoding="utf-8")
    paths = {key: (base / table.pop(key)).resolve() for key in ("fixture", "check") if key in table}
    task = build(Task, table, f"tasks.{name}", name=name, prompt=prompt, **paths)
    if not task.plan and not (task.prompt.strip() and task.providers):
        raise SuiteError(f"tasks.{name}: needs a prompt and providers, or a plan with slots")
    for key in (task.check, task.fixture):
        if key and not key.exists():
            raise SuiteError(f"tasks.{name}: {key} does not exist")
    if task.check and task.check.name in task.prompt:
        raise SuiteError(f"tasks.{name}: the prompt mentions the hidden check")
    return task


def load_suite(path, provider_args=()) -> Suite:
    """`provider_args` are `NAME=ARGS` strings appended to that provider's launch."""
    path = Path(path).resolve()
    data = path.read_bytes()
    table = tomllib.loads(data.decode("utf-8"))
    head, limits = table.get("suite", {}), table.get("limits")
    if limits is not None:
        missing = {"max_trials", "max_wall_seconds", "max_tokens"} - set(limits)
        if missing:
            raise SuiteError(f"limits: missing {sorted(missing)}")
        limits = build(Limits, limits, "limits")
    if head.get("start", "parent") not in ("parent", "repo"):
        raise SuiteError("suite.start is 'parent' or 'repo'")
    providers = {
        n: build(Provider, t, f"providers.{n}", name=n)
        for n, t in table.get("providers", {}).items()
    }
    for item in provider_args:
        name, _, text = item.partition("=")
        if name not in providers:
            raise SuiteError(f"--provider-arg names no provider of this suite: {name}")
        extra = providers[name].args + tuple(shlex.split(text))
        providers[name] = replace(providers[name], args=extra)
    arms = {n: build(Arm, t, f"arms.{n}", name=n) for n, t in table.get("arms", {}).items()}
    tasks = {n: load_task(n, t, path.parent) for n, t in table.get("tasks", {}).items()}
    if not (arms and tasks and providers):
        raise SuiteError("a suite needs [providers], [arms] and [tasks]")
    used = [p for t in tasks.values() for p in (*t.providers, *t.slots.values())]
    bad = sorted(set(used) - set(providers))
    bad += [p.cli for p in providers.values() if p.cli not in ("claude", "codex")]
    if bad:
        raise SuiteError(f"unknown provider or CLI: {bad}")
    return Suite(
        name=head.get("name", path.parent.name),
        path=path,
        digest=hashlib.sha256(data).hexdigest(),
        seed=head.get("seed", 19),
        repetitions=head.get("repetitions", 1),
        start=head.get("start", "parent"),
        limits=limits,
        providers=providers,
        arms=arms,
        tasks=tasks,
        fake=table.get("fake", {}),
    )
