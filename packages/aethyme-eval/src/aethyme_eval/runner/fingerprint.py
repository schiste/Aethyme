"""One attempt's recorded setup, and whether two arms' records can be compared."""

from __future__ import annotations

import json
import os
import re
from collections import Counter
from pathlib import Path

from ..shared.leaks import artifacts_present
from .machine import digest, surfaces, version

KEYS = ("cli", "aethyme", "plugins", "hooks", "mcp", "launch", "memory", "start", "files")


def executable_env(agent: dict) -> dict:
    """Resolve the CLI on the seat's own search path without copying secrets into the report."""
    env = dict(os.environ)
    env["PATH"] = agent.get("launch_env", {}).get("PATH", env.get("PATH", os.defpath))
    if agent["path"]:
        env["PATH"] = agent["path"] + os.pathsep + env["PATH"]
    return env


def fingerprint(agents: list, arm, start: str, *, live: bool) -> dict:
    """`agents` carry `cli`, `log_home`, `launch_env`, `provider_args` and `repo`."""
    record = {"cli": {}, "plugins": {}, "hooks": {}, "mcp": {}, "launch": {}, "memory": {}}
    record["start"] = start
    counts = Counter(agent["cli"] for agent in agents)
    tools, versions = {}, {}
    for agent in agents:
        cli = agent["cli"]
        # Preserve ordinary single-CLI keys. A repeated provider needs a stable seat name.
        seat = cli if counts[cli] == 1 else f"{cli}:{agent['slot']}"
        env = executable_env(agent)
        path = env["PATH"]
        if live:
            for binary in (cli, "aethyme"):
                if (binary, path) not in versions:
                    versions[binary, path] = version(binary, env)
        record["cli"][seat] = versions[cli, path] if live else "fake"
        tools[seat] = versions["aethyme", path] if live else (arm.aethyme or "fake")
        found = surfaces(cli, Path(agent["log_home"]))
        for key in ("plugins", "hooks", "mcp"):
            record[key][seat] = found[key]
        record["launch"][seat] = {
            "args": digest(agent["provider_args"]),
            "env_names": sorted(agent["env_names"]),
            "env": digest(agent["env_digest"]),
        }
        if cli == "claude":
            # Claude keeps memory by folder path, so a reused slot can carry it between trials.
            slug = re.sub(r"[^A-Za-z0-9]", "-", os.path.realpath(agent["cwd"]))
            notes = Path(agent["log_home"]) / "projects" / slug / "memory"
            record["memory"][seat] = digest(
                sorted((p.name, p.stat().st_size) for p in notes.rglob("*.md"))
            )
    # Keep the existing scalar when all seats agree. Mixed installs must
    # compare by seat too, without disclosing any local executable paths.
    record["aethyme"] = (
        next(iter(tools.values()), None) if len(set(tools.values())) <= 1 else digest(tools)
    )
    record["files"] = sorted({name for a in agents for name in artifacts_present(a["repo"])})
    return record


def facts(record: dict) -> dict:
    """One record as `(key, CLI or "") -> value`, so two CLIs are never compared together."""
    found = {}
    for key in KEYS:
        value = record[key]
        if key in ("cli", "plugins", "hooks", "mcp", "launch", "memory"):
            found.update({(key, cli): json.dumps(v, sort_keys=True) for cli, v in value.items()})
        else:
            found[(key, "")] = json.dumps(value, sort_keys=True)
    return found


def differences(records: dict, arms: dict) -> list[str]:
    """Reasons the arms cannot be compared. `records` maps arm name to its fingerprints."""
    reasons, values = set(), {}
    for name, found in records.items():
        values[name] = {}
        for record in found:
            for fact, value in facts(record).items():
                values[name].setdefault(fact, set()).add(value)
        reasons |= {
            f"{key} changed during the run within arm {name}"
            for (key, _), seen in values[name].items()
            if len(seen) > 1
        }
    names = list(values)
    for index, left in enumerate(names):
        for right in names[index + 1 :]:
            allowed = set(arms[left].intends) | set(arms[right].intends)
            shared = set(values[left]) & set(values[right])
            reasons |= {
                f"{fact[0]} differs between arms {left} and {right}"
                for fact in shared
                if fact[0] not in allowed and values[left][fact] != values[right][fact]
            }
    return sorted(reasons)
