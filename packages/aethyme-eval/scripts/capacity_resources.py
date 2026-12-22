"""Sample evaluator and live reader resources. Process-tree RSS sums resident pages."""

import os
import resource
import shutil
import subprocess
import sys
import time
from pathlib import Path


def cpu_time(value):
    days, _, clock = value.rpartition("-")
    seconds = 0.0
    for part in clock.split(":"):
        seconds = seconds * 60 + float(part)
    return seconds + (int(days) * 86400 if days else 0)


def io_bytes(pid):
    if sys.platform.startswith("linux"):
        try:
            fields = dict(
                line.split(":") for line in Path(f"/proc/{pid}/io").read_text().splitlines()
            )
            return int(fields["read_bytes"]) + int(fields["write_bytes"])
        except (OSError, KeyError, ValueError):
            return None
    if sys.platform == "darwin":
        # proc_pid_rusage RUSAGE_INFO_V2 includes physical disk read and written bytes.
        import ctypes

        buffer = (ctypes.c_uint64 * 24)()
        libproc = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True)
        if libproc.proc_pid_rusage(pid, 2, ctypes.byref(buffer)) == 0:
            return buffer[18] + buffer[19]
    return None


class Resources:
    def __init__(self, repo, limits):
        self.repo = repo
        self.limits = limits
        self.start = time.monotonic()
        children = resource.getrusage(resource.RUSAGE_CHILDREN)
        self.child_cpu = children.ru_utime + children.ru_stime
        self.volume_used = shutil.disk_usage(repo).used
        self.own_cpu = time.process_time()
        self.io_baseline = io_bytes(os.getpid())
        self.io_max = {}
        self.peak = {
            "wall_seconds": 0.0,
            "cpu_seconds": 0.0,
            "rss_mib": 0.0,
            "io_mib": 0.0,
            "disk_mib": 0.0,
        }
        self.unavailable = set()

    def sample(self):
        if sys.platform == "darwin":
            if __package__:
                from .capacity_darwin import tree as read_tree
            else:
                from capacity_darwin import tree as read_tree
            tree = read_tree()
        else:
            with subprocess.Popen(
                ["ps", "-ax", "-o", "pid=,ppid=,rss=,time="],
                text=True,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
            ) as process:
                try:
                    output, _ = process.communicate(timeout=2)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.communicate()
                    raise
                if process.returncode:
                    raise ValueError("process resource sampling failed")
            rows = output.splitlines()
            tree = {}
            for row in rows:
                pid, parent, rss, cpu = row.split()
                if int(pid) != process.pid:
                    tree[int(pid)] = (int(parent), int(rss), cpu_time(cpu))
        selected = {os.getpid()}
        while True:
            descendants = {pid for pid, row in tree.items() if row[0] in selected}
            if descendants <= selected:
                break
            selected.update(descendants)
        live = selected.intersection(tree)
        children = resource.getrusage(resource.RUSAGE_CHILDREN)
        cpu = (
            time.process_time()
            - self.own_cpu
            + children.ru_utime
            + children.ru_stime
            - self.child_cpu
            + sum(tree[pid][2] for pid in live if pid != os.getpid())
        )
        for pid in live:
            value = io_bytes(pid)
            if value is None:
                # A child may exit between the process snapshot and the I/O
                # query. Keep its last measured high-water mark if available.
                try:
                    os.kill(pid, 0)
                except ProcessLookupError:
                    if pid in self.io_max:
                        continue
                except PermissionError:
                    pass
                self.unavailable.add("io_mib")
            else:
                value -= (self.io_baseline or 0) if pid == os.getpid() else 0
                self.io_max[pid] = max(value, self.io_max.get(pid, 0))
        values = {
            "wall_seconds": time.monotonic() - self.start,
            "cpu_seconds": cpu,
            "rss_mib": sum(tree[pid][1] for pid in live) / 1024,
            "io_mib": sum(self.io_max.values()) / 1048576,
            "disk_mib": max(0, shutil.disk_usage(self.repo).used - self.volume_used) / 1048576,
        }
        for key, value in values.items():
            self.peak[key] = max(value, self.peak[key])
        return [
            key
            for key, cap in self.limits.items()
            if cap is not None and (key in self.unavailable or values[key] >= cap)
        ]
