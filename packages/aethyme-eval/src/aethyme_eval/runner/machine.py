"""Record the personal setup every arm runs with: names and digests, never values.

The runner uses the machine's own Claude and Codex logins, settings, plugins,
hooks and MCP servers, so it records them to tell whether two arms were run
under the same ones. It only reads; it writes no agent configuration.
"""

from __future__ import annotations

import hashlib
import json
import tomllib
from pathlib import Path

from ..shared.proc import run_bounded


def digest(value) -> str:
    text = json.dumps(value, sort_keys=True, default=str)
    return hashlib.sha256(text.encode()).hexdigest()[:16]


def read_table(path: Path) -> dict:
    try:
        text = path.read_text(encoding="utf-8")
        return tomllib.loads(text) if path.suffix == ".toml" else json.loads(text)
    except (OSError, ValueError):
        return {}


def surfaces(cli: str, home: Path) -> dict:
    """Enabled plugins, hooks and MCP servers of one CLI, from its own files."""
    if cli == "claude":
        settings = read_table(home / "settings.json")
        servers = read_table(
            home / ".claude.json" if home.name != ".claude" else home.parent / ".claude.json"
        ).get("mcpServers", {})
        plugins = sorted(k for k, on in settings.get("enabledPlugins", {}).items() if on)
        versions = read_table(home / "plugins" / "installed_plugins.json").get("plugins", {})
        installed = {
            name: [entry.get("version") for entry in versions.get(name, [])] for name in plugins
        }
        hooks = settings.get("hooks", {})
    else:
        settings = read_table(home / "config.toml")
        servers = settings.get("mcp_servers", {})
        plugins = sorted(
            k for k, v in settings.get("plugins", {}).items() if v.get("enabled", True)
        )
        installed, hooks = plugins, read_table(home / "hooks.json")
    # Only the server's name and transport go into the digest: no URL, header or env value.
    shapes = {
        name: [s.get("type"), Path(str(s.get("command", ""))).name] for name, s in servers.items()
    }
    return {
        "plugins": {"names": plugins, "digest": digest(installed)},
        "hooks": {"names": sorted(hooks.get("hooks", hooks)), "digest": digest(hooks)},
        "mcp": {"names": sorted(shapes), "digest": digest(shapes)},
    }


def version(binary: str, env: dict) -> str | None:
    try:
        result = run_bounded(
            [binary, "--version"], env=env, timeout=30, capture_output=True, text=True
        )
    except OSError:
        return None
    return result.stdout.strip()[:80] if result.returncode == 0 else None
