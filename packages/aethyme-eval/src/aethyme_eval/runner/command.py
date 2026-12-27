"""The exact agent invocation: plain per-provider settings, prompt as one argument."""

from __future__ import annotations

import shlex


def agent_argv(provider, session_id: str, *, headless: bool = False, extra=()) -> list[str]:
    """Everything but the prompt. No flag here grants trust or permissions."""
    model = provider.model
    if provider.cli == "claude":
        argv = ["claude", *(["-p"] if headless else []), *(["--model", model] if model else [])]
        return [*argv, "--session-id", session_id, *provider.args, *extra]
    argv = ["codex", *(["-m", model] if model else []), *provider.args, *extra]
    return [*argv, "exec"] if headless else argv


def shell_line(spec: dict) -> str:
    """One line for a tab's shell. The prompt is read from its file by the shell."""
    parts = []
    if spec["env"] or spec["path"]:
        parts.append("env")
        if spec["path"]:
            parts.append(f'PATH={shlex.quote(spec["path"])}:"$PATH"')
        parts += [f"{key}={shlex.quote(value)}" for key, value in sorted(spec["env"].items())]
    parts += [shlex.quote(arg) for arg in spec["argv"]]
    parts.append(f'"$(cat {shlex.quote(spec["prompt_file"])})"')
    return " ".join(parts)
