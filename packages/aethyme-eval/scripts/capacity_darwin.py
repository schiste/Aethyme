"""Read only our process tree. Avoid a full-system ps subprocess for every sample."""

import ctypes
import os


def tree():
    lib = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True)
    timebase = (ctypes.c_uint32 * 2)()
    if ctypes.CDLL(None).mach_timebase_info(ctypes.byref(timebase)) or not all(timebase):
        raise ValueError("unavailable Mach clock")
    tick_seconds = timebase[0] / timebase[1] / 1_000_000_000
    children = (ctypes.c_int * 256)()
    data = (ctypes.c_uint64 * 24)()
    pending = [(os.getpid(), os.getppid())]
    observed = {}
    while pending:
        pid, parent = pending.pop()
        if pid in observed:
            continue
        if lib.proc_pid_rusage(pid, 2, ctypes.byref(data)):
            try:
                os.kill(pid, 0)
            except ProcessLookupError:
                continue
            raise ValueError("unavailable process sample")
        # rusage_info_v2 stores a 16-byte UUID before the timing fields.
        observed[pid] = (parent, data[8] / 1024, (data[2] + data[3]) * tick_seconds)
        n = lib.proc_listchildpids(pid, children, ctypes.sizeof(children))
        if n < 0 or n >= len(children) or len(observed) > 1024:
            raise ValueError("incomplete process tree")
        pending.extend((child, pid) for child in children[:n] if child > 0)
    return observed
