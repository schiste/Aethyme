"""The report as a few lines of text."""

from __future__ import annotations


def number(value) -> str:
    return "unknown" if value is None else f"{value:g}"


def render(report: dict) -> str:
    lines = [f"suite {report['suite']} ({report['backend']}), run {report['run_id']}"]
    if report["halted"]:
        lines.append(f"HALTED: {report['halted']}")
    for name, arm in report["arms"].items():
        metrics = arm["metrics_over_ended_turns"]
        shown = ", ".join(f"{k} {number(v['median'])}" for k, v in metrics.items())
        lines.append(
            f"  {name}: {arm['successes']}/{arm['judged']} succeeded of {arm['trials']}"
            f" trials; medians: {shown}"
        )
    for name, values in report["paired"].items():
        for metric, found in values.items():
            lines.append(
                f"  {name} {metric}: mean {number(found['mean'])} over {found['pairs']}"
                f" pairs, 95% CI {found['ci95'] or 'unknown'}"
            )
    lines += [f"  not comparable: {reason}" for reason in report["comparison_refused"]]
    lines += [
        f"  unsuccessful: {r['id']}: {r['outcome'] or 'not run'} {r['detail']}"
        for r in report["unsuccessful"]
    ]
    lines += [f"  note: {text}" for text in report["limits_of_this_result"]]
    return "\n".join(lines)
