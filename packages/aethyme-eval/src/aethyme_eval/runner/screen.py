"""Recognise a prompt the runner will not answer, from the visible terminal text.

The runner never types. A recognised menu only names the outcome. Spaces are
ignored because a redrawing TUI drops and adds them.
"""

from __future__ import annotations

PATTERNS = (
    (
        "blocked_trust",
        (
            "trustthisfolder",
            "trustthefiles",
            "trustthecontents",
            "trustthisdirectory",
            "projectyoucreatedoroneyoutrust",
            "notinsideatrusteddirectory",
            "allowcodextoworkinthisfolder",
        ),
    ),
    (
        "launch_failed",
        (
            "commandnotfound:claude",
            "commandnotfound:codex",
            "claude:commandnotfound",
            "codex:commandnotfound",
            "env:claude:nosuchfile",
            "env:codex:nosuchfile",
            "unexpectedargument",
            "unknownoption",
        ),
    ),
    (
        "blocked_approval",
        (
            "doyouwanttoproceed",
            "doyouwanttomakethisedit",
            "doyouwanttocreate",
            "wouldyouliketorunthefollowingcommand",
            "wouldyouliketomakethefollowingedits",
            "allowcommand?",
        ),
    ),
    (
        "rate_limited",
        ("you'vehityourlimit", "usagelimitreached", "ratelimitexceeded", "you'vehityourusagelimit"),
    ),
)


def classify(screen: str, *, log_state: str) -> str | None:
    """Before any log exists only trust and launch errors can show; after it, the rest."""
    text = "".join(screen.split()).lower()
    early = ("blocked_trust", "launch_failed")
    for outcome, needles in PATTERNS:
        if (outcome in early) != (log_state == "none") and outcome != "rate_limited":
            continue
        if any(needle in text for needle in needles):
            return outcome
    return None
