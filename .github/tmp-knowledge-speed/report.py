"""Temporary: fewest Git children and the printed medians."""
import statistics

from common import sides


def counts(call):
    """Fewest Git children of three calls a side: periodic work adds to one."""
    found = {}
    for _ in range(3):
        for side in sides:
            result = call(side)
            if side not in found or result[2] < found[side][2]:
                found[side] = result
    return found


def report(name, samples, children):
    for side in sides:
        values = sorted(samples[side])
        p95 = values[min(len(values) - 1, int(len(values) * 0.95))]
        print(f"RESULT {name} side={side} n={len(values)} median_ms={statistics.median(values):.1f} "
              f"p95_ms={p95:.1f} git_children={children[side]}")


