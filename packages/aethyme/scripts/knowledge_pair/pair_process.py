"""Bound the process tree of an isolated paired-install rehearsal."""
import os
import signal
import subprocess
import time

from pair_fixture import NAMES, digest, pair, require


def coverage(reply):
    row = reply.get("knowledge_coverage")
    if row is None:
        return None
    require(row["schema_version"] == 1 and row["surface"] == "client_delivery"
            and row["terminal"] == "success", "coverage schema")
    keys = ("expected", "observed", "open", "duration_ms")
    require(all(type(row[k]) is int and row[k] >= 0 for k in keys), "coverage count")
    return {k: row[k] for k in keys}


def runner(repo, env, report):
    def call(label, cmd, extra=None, stdin="", refusal=None):
        started = time.monotonic()
        limit = 900 if cmd[0] == "/bin/sh" else 180
        with subprocess.Popen(cmd, cwd=repo, env={**env, **(extra or {})}, text=True,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, start_new_session=True) as child:
            try:
                out, err = child.communicate(input=stdin, timeout=limit)
            except subprocess.TimeoutExpired:
                # The child has a private session. Never signal the caller's group.
                try:
                    os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                child.communicate()
                report["steps"].append(dict(name=label, exit=None, outcome="timeout",
                                            ms=round(1000 * (time.monotonic() - started), 2)))
                raise RuntimeError(label + " timed out") from None
        status = child.returncode
        if refusal:
            outcome = "refused" if status > 0 and refusal in out + err else "unexpected"
        else:
            outcome = "success" if status == 0 else "unexpected"
        report["steps"].append(dict(name=label, exit=status, outcome=outcome,
                                    ms=round(1000 * (time.monotonic() - started), 2)))
        require(outcome != "unexpected", label)
        return out

    return call


def verify(call, dest, managed, manifests, version, side, expected):
    bundle = (managed / "current").resolve(strict=True)
    require(bundle.parent == managed / "versions" and
            all((dest / n).resolve(strict=True) == bundle / n for n in NAMES), "split pair")
    require(pair(dest) == expected and
            (bundle / "manifest.sha256").read_text().strip() == digest(manifests[side]),
            "pair or manifest drift")
    for binary in NAMES:
        identity = call("version", [dest / binary, "--version"])
        require(identity.split()[1] == version, "version skew")
    return bundle
