"""Markdown for a result and for a comparison. No question text, no local paths."""

from __future__ import annotations

from .metrics import aggregate

SCOPES = {"all": None, "large": True, "rest": False}
COLUMNS = ("hit1", "hit3", "hit8", "hit25", "p3", "ceil", "r8", "mrr", "all8", "all3")
# What a default install runs: knowledge is off unless a repository turns it on, and
# the document scan and tracked index need their own variables even then (README.md).
INSTALL = {
    "code": "default",
    "code-text": "default",
    "doc-explore": "default",
    "doc-text": "default",
    "doc-scan": "optional",
    "doc-tracked": "optional",
    "brief": "optional",
}


def summarize(records: list[dict]) -> list[dict]:
    """One aggregate per suite, repository size and engine."""
    keys = dict.fromkeys((r["suite"], r["label"]) for r in records)
    rows = []
    for suite, label in sorted(keys, key=lambda k: k[0]):
        for scope, large in SCOPES.items():
            chosen = [
                r for r in records
                if r["suite"] == suite and r["label"] == label and large in (None, r["large"])
            ]
            if chosen:
                rows.append({"suite": suite, "scope": scope, "label": label, **aggregate(chosen)})
    return rows


def tables(summary: list[dict]) -> list[str]:
    head = (
        "| suite | install | repos | engine | n | hit@1 | hit@3 | hit@8 | hit@25 | P@3 | P@3 max"
        " | R@8 | MRR | all@8 | all@3 (brief) | median s | p90 s |"
    )
    out = []
    for level, title in (("file", "Right file"), ("lines", "Right lines")):
        out += [f"## {title}", "", head, "|" + " --- |" * 17]
        for row in summary:
            cells = [row["suite"], INSTALL[row["suite"]], row["scope"], row["label"], str(row["n"])]
            if level in row:
                never = ("hit8", "hit25", "r8") if row["suite"] == "brief" else ()
                for metric in COLUMNS:
                    value = None if metric in never else row[level].get(metric)
                    cells.append("n/a" if value is None else f"{value:.3f}")
                cells += [f"{row['median_s']:.2f}", f"{row['p90_s']:.2f}"]
            else:
                cells += ["unsupported" if row["unsupported"] else "-"] + [""] * 11
            out.append("| " + " | ".join(cells) + " |")
        out.append("")
    notes = [
        f"- {r['suite']} {r['label']}: {r['uncovered']} questions not covered by any record"
        f" (excluded), {r['errors']} errors"
        for r in summary
        if r["scope"] == "all" and (r["uncovered"] or r["errors"])
    ]
    return out + notes + [""]


def comparison(result: dict, old_label: str, new_label: str) -> list[str]:
    out = [f"## {old_label} to {new_label}", ""]
    for suite, data in result.items():
        mean, low, high = data["seconds"]
        out += [
            f"### {suite} [{INSTALL[suite]}] (n={data['n']}): {data['flag']}",
            "",
            f"Mean seconds per question {mean:+.3f} [{low:+.3f}, {high:+.3f}].",
            "",
        ]
        if data["flag"] == "NOTHING MOVED":
            continue
        out += ["| level | metric | before | change | 95% CI | verdict |", "|" + " --- |" * 6]
        out += [
            f"| {r['level']} | {r['metric']} | {r['old']:.3f} | {r['diff']:+.3f} |"
            f" {r['low']:+.3f} to {r['high']:+.3f} | {r['verdict']} |"
            for r in data["rows"]
        ]
        out.append("")
    return out
