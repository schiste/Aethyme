"""Seconds of the slowest units of the last `cargo --timings` report."""
import json, re, sys
html = open("target/cargo-timings/cargo-timing.html").read()
units = json.loads(re.search(r"const UNIT_DATA = (\[.*?\]);\n", html, re.S)[1])
print(f"UNITS {sys.argv[1]}: {len(units)} compiled;", ", ".join(
    f"{u['name']}{u.get('target', '')} {u['duration']:.0f}s" for u in sorted(units, key=lambda u: -u["duration"])[:8]))
